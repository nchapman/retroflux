"""Build private test candidates from the five published v0.1.0 source archives."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from package_core import ANDROID_RUSTFLAGS, TARGETS, check_library, digest, metadata, sums


VERSION = "0.1.0"
# Pin the reviewed release assets, not a mutable branch or a downloaded checksum.
SOURCES = {
    "retroflux": "4a03821a682d427858bfeb86f2690d0d734d2cc26b477b53d452fe3d56f989d9",
    "retroflux-gb": "0ea9333845a42ecdb4f56362b336244aa8c95a2a0ce3716c0462e0bd207618a3",
    "retroflux-gba": "eb1b6c3b77b59bb011c7d416c27cd586188b1d83481d1c1679d0b4efdb3e2e42",
    "retroflux-nes": "8b2df0f733b4c0c98b5bd5fb885c80b0a0b66189d996f70186b4af4fafdbd609",
    "retroflux-snes": "d5642c29faa5a51d2167bebd475631b44045deaedef4131b06917bd648fb0e28",
}
HOSTS = {
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-unknown-linux-gnu": "linux-x86_64",
    "x86_64-pc-windows-msvc": "windows-x86_64",
}
ANDROID = "aarch64-linux-android"
EXPORTS = set("""
    api_version init deinit get_system_info get_system_av_info set_environment
    set_video_refresh set_audio_sample set_audio_sample_batch set_input_poll
    set_input_state set_controller_port_device reset run serialize_size serialize
    unserialize cheat_reset cheat_set load_game load_game_special unload_game
    get_region get_memory_data get_memory_size
""".split())


def run(*args, cwd, env=None, timeout=120):
    # A cold frontend build (particularly under emulation) can take many minutes.
    if args[0] == "cargo":
        timeout = 2700
    subprocess.run(args, cwd=cwd, env=env, check=True, timeout=timeout)


def unpack(root, sources):
    revisions = {}
    for name, expected in SOURCES.items():
        filename = f"{name}-{VERSION}-source.tar.gz"
        if sources:
            archive = sources / filename
        else:
            archive = root / filename
            url = f"https://github.com/nchapman/{name}/releases/download/v{VERSION}/{filename}"
            run("curl", "-qfsSL", "--proto", "=https", "--max-filesize", "4194304",
                "--max-time", "45", "--retry", "1", "-o", archive, url, cwd=root)
        if digest(archive) != expected:
            raise ValueError(f"source checksum mismatch: {filename}")
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(root, filter="data")
            revisions[name] = tar.pax_headers["comment"]  # git archive commit
    return revisions


def build_env(root):
    env = os.environ.copy()
    for key in ("RUSTFLAGS", "CARGO_BUILD_TARGET", "CARGO_TARGET_DIR"):
        env.pop(key, None)
    mappings = [(Path.home(), "/home/build"), (root, "/src")]
    # rustc applies the last matching prefix first. Preserve paths with spaces.
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
        f"--remap-path-prefix={path}={alias}" for path, alias in mappings
    )
    return env


def library(source, stem, out, target):
    name = stem + TARGETS[target]
    original = name if target == "windows-x86_64" else f"lib{stem}{Path(name).suffix}"
    dest = out / name
    shutil.copy2(source / original, dest)
    if target == "macos-arm64":
        run("install_name_tool", "-id", f"@rpath/{name}", dest, cwd=out)
        run("codesign", "--force", "--sign", "-", dest, cwd=out)
    check_library(dest.read_bytes(), target)
    return dest


def probe(bin_dir, core, work, rom=None):
    exe = ".exe" if sys.platform == "win32" else ""
    content = ["--content", rom] if rom else []
    subprocess.run([bin_dir / f"retroflux-lab{exe}", "conformance", "--core", core,
                    *content, "--require-state", "--require-save"],
                   cwd=work, timeout=120, check=True)
    result = subprocess.run([bin_dir / f"retroflux{exe}", "run", "--core", core,
                             "--headless", "--frames", "60", *([rom] if rom else [])],
                            cwd=work, capture_output=True, text=True, timeout=120)
    print(result.stdout, result.stderr, flush=True)
    result.check_returncode()
    if "Frames: 60" not in result.stdout.splitlines():
        raise ValueError(f"incomplete headless run: {core.name}")


def build_frontend(src, host, env, *, frozen):
    args = ("cargo", "build", "--frozen" if frozen else "--locked", "--release", "--target", host)
    tools = ("-p", "retroflux-lab", "-p", "retroflux-pulse-libretro")
    if (src / "sdk/Cargo.toml").is_file():
        # The two locked workspaces share an explicit CARGO_TARGET_DIR.
        run(*args, "-p", "retroflux", cwd=src, env=env)
        run(*args, *tools, cwd=src / "sdk", env=env)
    else:  # Published monorepo sources.
        run(*args, "-p", "retroflux", *tools, cwd=src, env=env)


def frontend(src, out, host, env, work, *, cores=None, frozen=False):
    build_frontend(src, host, env, frozen=frozen)
    release = src / "target" / host / "release"
    exe = ".exe" if host.endswith("msvc") else ""
    for app in ("retroflux", "retroflux-lab"):
        shutil.copy2(release / (app + exe), out)
    pulse = library(release, "retroflux_pulse_libretro", cores or out, HOSTS[host])
    probe(out, pulse, work)
    return out / ("retroflux-lab" + exe)


def probe_name(port):
    return "conformance.sfc" if port == "snes" else f"conformance.{port}"


def cartridge(src, port, work, env):
    rom = work / probe_name(port)
    if port == "gba":
        run(sys.executable, "tools/mkrom.py", "tests/probes/conformance.s", rom, cwd=src)
    else:
        run("cargo", "run", "--locked", "--release", "--example", "conformance",
            "--", rom, cwd=src, env=env)
    return rom


def android_env(env, tools):
    cc = str(tools / "aarch64-linux-android24-clang")
    # Cargo ignores the target's own RUSTFLAGS variable when this one is set.
    flags = "\x1f".join([env["CARGO_ENCODED_RUSTFLAGS"], ANDROID_RUSTFLAGS])
    return dict(env, CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=cc, CARGO_ENCODED_RUSTFLAGS=flags,
                CC_aarch64_linux_android=cc, AR_aarch64_linux_android=str(tools / "llvm-ar"))


def android_core(src, name, stem, out, env, ndk):
    prebuilt = "darwin-x86_64" if sys.platform == "darwin" else "linux-x86_64"
    tools = ndk / "toolchains/llvm/prebuilt" / prebuilt / "bin"
    cross = android_env(env, tools)
    run("cargo", "build", "--locked", "--release", "--target", ANDROID,
        "--lib", "-p", name + "-libretro", cwd=src, env=cross)
    core = library(src / "target" / ANDROID / "release", stem, out, "android-arm64")
    exports = subprocess.check_output([tools / "llvm-nm", "-D", "--defined-only",
                                       "--extern-only", core], text=True, timeout=30)
    check_exports(exports)


def check_exports(exports):
    functions = {fields[-1] for line in exports.splitlines()
                 if len(fields := line.split()) >= 2 and fields[-2] == "T"}
    missing = {"retro_" + name for name in EXPORTS} - functions
    if missing:
        raise ValueError(f"missing libretro exports: {sorted(missing)}")


def manifest(folder, target, revisions):
    record = {"target": target, "version": VERSION, "commits": revisions,
              "checks": "static only; desktop metadata" if target == "android-arm64"
              else "Lab conformance and 60-frame headless playback"}
    (folder / "BUILD.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    hashes = {}
    for item in folder.iterdir():
        if target == "macos-arm64" and os.access(item, os.X_OK):
            run("codesign", "--verify", "--strict", item, cwd=folder)
        hashes[item.name] = digest(item)
    (folder / "SHA256SUMS").write_bytes(sums(hashes))
    print(target, sums(hashes).decode(), sep="\n")


def build(root, sources, ndk):
    info = subprocess.check_output(["rustc", "-vV"], text=True, timeout=30)
    host = next(line[6:] for line in info.splitlines() if line.startswith("host: "))
    if host not in HOSTS or "release: 1.99.0" not in info.splitlines():
        raise ValueError("expected Rust 1.99.0 on a supported desktop host")
    if ndk and host.endswith("msvc"):
        raise ValueError("Android builds require a Linux or macOS host")
    revisions = unpack(root, sources)
    env = build_env(root)
    stage = root / "candidates"
    stage.mkdir(mode=0o700)
    desktop = stage / HOSTS[host]
    desktop.mkdir()
    android = stage / "android-arm64"
    if ndk:
        android.mkdir()
    work = root / "probes"
    work.mkdir()
    lab = frontend(root / f"retroflux-{VERSION}", desktop, host, env, work)
    for name in revisions:
        if name == "retroflux":
            continue
        src = root / f"{name}-{VERSION}"
        core_id = name.replace("-", "_")
        stem = core_id + "_libretro"
        run("cargo", "build", "--locked", "--release", "--target", host,
            "--lib", "-p", name + "-libretro", cwd=src, env=env)
        core = library(src / "target" / host / "release", stem, desktop, HOSTS[host])
        rom = cartridge(src, name.removeprefix("retroflux-"), work, env)
        probe(desktop, core, work, rom)
        run(lab, "core-info", "--core", core, "--metadata", "libretro/core-info.toml",
            "--output-dir", desktop, cwd=src)
        info_file = desktop / (stem + ".info")
        metadata(info_file, core_id, VERSION)
        if ndk:
            android_core(src, name, stem, android, env, ndk)
            shutil.copy2(info_file, android)
    manifest(desktop, HOSTS[host], revisions)
    if ndk:
        manifest(android, "android-arm64", revisions)
    return stage


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--probes", type=Path, help="save the four original test inputs in a separate new directory")
    parser.add_argument("--sources", type=Path, help="directory of release tarballs instead of HTTPS")
    parser.add_argument("--android-ndk", type=Path, help="also cross-compile arm64-v8a cores")
    parser.add_argument("--output", required=True, type=Path, help="new private candidate directory")
    args = parser.parse_args()
    out = args.output.absolute()
    if out.exists() or out.is_symlink():
        parser.error("choose a new --output directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = build(Path(tmp).resolve(), args.sources, args.android_ndk and args.android_ndk.resolve())
        if args.probes:
            args.probes.mkdir(mode=0o700, parents=True)
            for port in ("gb", "gba", "nes", "snes"):
                shutil.copy2(Path(tmp) / "probes" / probe_name(port), args.probes)
        # Claim the name exclusively even if it appeared during compilation.
        out.mkdir(mode=0o700)
        for folder in stage.iterdir():
            folder.rename(out / folder.name)
    print(f"Private candidates (not distribution packages): {out}")


if __name__ == "__main__":
    main()
