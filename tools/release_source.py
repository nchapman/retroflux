"""Archive one clean, tagged public product and its locked Cargo sources."""

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import tomllib

import pgo
import release_notices
from package_core import ANDROID_RUSTFLAGS


# Releasing a standalone core does not authorize it as a frontend dependency.
GIT_PRODUCTS = ("retroflux", "retroflux-nes", "retroflux-snes", "retroflux-gb", "retroflux-gba",
                "retroflux-psx", "retroflux-genesis", "retroflux-p8", "retroflux-pico")
PRODUCTS = (*GIT_PRODUCTS, "retroflux-dc", "retroflux-ng")
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
GIT = re.compile(r"git\+https://github\.com/nchapman/(retroflux(?:-[a-z][a-z0-9]*)?)\.git\?rev=([a-f0-9]{40})#\2")
PRIVATE_SUFFIXES = {".sav", ".srm", ".rtc", ".prev", ".auto", ".rfr", ".rfm", ".rft", ".gb", ".gbc", ".gba", ".nes", ".sfc",
                    ".smc", ".chd", ".cue", ".iso", ".bin", ".rom", ".zip", ".7z", ".zst", ".pem", ".key"}
PGO_BUILD = "python3 pgo/pgo.py build"
HEADER = "crates/retroflux-libretro-sys/libretro.h"
# These crates omit the repository license from their crates.io packages. Use
# the commit recorded in the checksummed .cargo_vcs_info.json, never HEAD.
EXTRA = {
    "chd": ("SnowflakePowered/chd-rs", "LICENSE.md", "5e43cc088d55f3740675ae6cb74f1fb69c62958ff6c3ac043ae649281785e788"),
    "harfrust": ("harfbuzz/harfrust", "LICENSE", "3a7c3f0b887abb7c638faf022d29257418458614c6724b120ceeffb279f9c7d2"),
    "sdl2-sys": ("rust-sdl2/rust-sdl2", "LICENSE", "df7af208e28b219a02bfa6efb733ed70c96b35e13aa09064c3c999919790dd4c"),
    "taffy": ("DioxusLabs/taffy", "LICENSE", "f97daf1a0124413dccf399a4e6626b4b74acd05282f80b6d64ac82225650b77a"),
}


def git(repo, *args):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=repo, timeout=120,
                                   env=dict(env, GIT_NO_REPLACE_OBJECTS="1"))


def export(source, root, version, product):
    revision = git(source, "rev-parse", "HEAD").decode().strip()
    if (git(source, "rev-parse", "--show-prefix").strip()
            or git(source, "rev-parse", f"refs/tags/v{version}^{{commit}}").decode().strip() != revision
            or git(source, "status", "--porcelain", "--ignore-submodules=none", "--untracked-files=normal")):
        raise ValueError(f"expected a clean worktree root at v{version}")
    archive = root.parent / "source.tar"
    git(source, "archive", "--format=tar", f"--output={archive}", revision)
    with tarfile.open(archive) as tar:
        for item in tar:
            path = Path(item.name.lower())
            if product in ("retroflux-dc", "retroflux-ng") and (
                    path.parts[0] in {"private", "cores", ".pi"} or path.name in {"lock.json", "review.json"}
                    or path.suffix in {".dylib", ".dll", ".so", ".gdi", ".cdi", ".vmu", ".vms", ".raw", ".nv", ".nvram", ".fs"}):
                raise ValueError("unexpected private or generated release input")
            if (not (item.isfile() or item.isdir()) or path.parts[0] in {"vendor", "target", "notices", "revision", "rebuild.txt", "pgo"}
                    or set(path.parts) & {".cargo", ".gitmodules", ".retroflux", "firmware", "roms", "saves", "states", "recordings"}
                    or path.name.startswith(".env") and path.name != ".env.example"
                    or path.name.endswith(".local.toml")
                    or path.suffix in PRIVATE_SUFFIXES or path.suffix.startswith(".state")):
                raise ValueError("unexpected private or generated release input")
            tar.extract(item, root, filter="data")
    (root / "REVISION").write_text(revision + "\n", encoding="ascii")
    return revision


def cargo(root, home, *args):
    # No global Cargo patches, path overrides, credentials or warm caches.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "GIT_"))}
    env.update(CARGO_HOME=str(home), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return subprocess.check_output(["cargo", *args], cwd=root, env=env, timeout=900)


def locked(root, product, version):
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    if (manifest["workspace"]["package"]["version"] != version
            or manifest.get("package", {}).get("name", "retroflux") != product):
        raise ValueError("unexpected workspace product or version")
    packages = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    ids = {(p["name"], p["version"], p.get("source")) for p in packages}
    required = ((product, "retroflux-lab", "retroflux-pulse-libretro") if product == "retroflux"
                else (product, product + "-libretro"))
    if any((name, version, None) not in ids for name in required):
        raise ValueError("product or version does not match lockfile")
    for name, _, source in ids:
        if source and source != REGISTRY:
            pin = GIT.fullmatch(source)
            expected = name if product == "retroflux" else "retroflux"
            if not pin or pin[1] != expected or expected not in GIT_PRODUCTS:
                raise ValueError(f"unexpected or unpinned dependency: {name}")
    if product != "retroflux":
        pins = {source for _, _, source in ids if source and source != REGISTRY}
        if len(pins) != 1 or not any(name == "retroflux-sdk" and source in pins for name, _, source in ids):
            raise ValueError("expected one SDK pin")
    return ids


def upstream_license(repo, revision, filename, digest):
    if not re.fullmatch("[a-f0-9]{40}", revision):
        raise ValueError("invalid license revision")
    url = f"https://raw.githubusercontent.com/{repo}/{revision}/{filename}"
    data = subprocess.check_output(["curl", "-qfsS", "--retry", "2", "--max-filesize", "1048576", url], timeout=90)
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"unreviewed license for {repo}")
    return data


def verify_crate(path):
    # Metadata verifies resolution, not the presence of every source file.
    files = json.loads((path / ".cargo-checksum.json").read_bytes())["files"]
    for name, expected in files.items():
        if hashlib.sha256((path / name).read_bytes()).hexdigest() != expected:
            raise ValueError(f"vendored checksum mismatch: {path.name}/{name}")


def notices(root, packages):
    dest = root / "notices"
    index = []
    for package in packages:
        path = Path(package["manifest_path"]).parent
        if not package["source"]:
            if not path.is_relative_to(root):
                raise ValueError("external workspace path")
            continue
        name, license_id = package["name"], package["license"]
        if not path.is_relative_to(root / "vendor") or not license_id:
            raise ValueError(f"missing vendored source or license for {name}")
        verify_crate(path)
        if any(p.name.upper().startswith(("LICENSE", "UNLICENSE", "COPYING")) for p in path.iterdir()):
            notice = f"vendor/{path.name}"
        elif package["source"].startswith("git+https://github.com/nchapman/retroflux.git?"):
            notice = "notices/retroflux/LICENSE"
        elif (name == "stats_alloc" and package["source"] == REGISTRY
              and package["version"] == "0.1.10" and license_id == "MIT"):
            # Neither the crate nor its upstream revision includes a license file.
            notice = "notices/LICENSE-stats_alloc"
            (root / notice).write_bytes(Path(__file__).with_name("LICENSE-stats_alloc").read_bytes())
        elif name in EXTRA:
            repo, filename, digest = EXTRA[name]
            revision = json.loads((path / ".cargo_vcs_info.json").read_bytes())["git"]["sha1"]
            notice = f"notices/LICENSE-{name}"
            (root / notice).write_bytes(upstream_license(repo, revision, filename, digest))
        elif "Apache-2.0" in license_id and " AND " not in license_id:
            notice = "vendor/serde/LICENSE-APACHE"
        elif license_id == "MIT" and (name.startswith("objc") or name in {"block2", "dispatch"}):
            # Original Steven Sheldon MIT notice, also used by the objc2 workspace.
            notice = "notices/LICENSE-objc2-MIT"
            if not (root / notice).exists():
                (root / notice).write_bytes(upstream_license(
                    "madsmtm/objc2", "4fc083f1c6d6784577e38b0ee8dbd344481e2fd2", "LICENSE.txt",
                    "e353f37b12aefbb9f9b29490e837cfee05d9bda70804b3562839a3285c1df1e5"))
        else:
            raise ValueError(f"missing license text: {name}")
        if not (root / notice).exists():
            raise ValueError(f"missing {notice}")
        index.append(f"{name}\t{package['version']}\t{license_id}\t{notice}")
    (dest / "DEPENDENCIES.txt").write_text("\n".join(sorted(index)) + "\n", encoding="utf-8")


def vendor(source, root, product, version, revision):
    ids = locked(root, product, version)
    if any((parent / ".cargo" / file).exists() for parent in root.parents for file in ("config", "config.toml")):
        raise ValueError("unexpected ancestor Cargo config")
    home = root.parent / "cargo"
    metadata = ("metadata", "--format-version=1", "--all-features")
    if product == "retroflux":
        repo, header = source, root / HEADER
    else:
        # Cargo packages individual SDK crates, omitting the workspace license.
        # Locate its exact Git checkout before activating source replacement.
        packages = json.loads(cargo(root, home, *metadata, "--locked"))["packages"]
        sdk = next(p for p in packages if p["name"] == "retroflux-sdk")
        pin = GIT.fullmatch(sdk["source"] or "")
        if not pin or pin[1] != "retroflux":
            raise ValueError("expected a pinned Git SDK")
        revision = pin[2]
        repo = Path(sdk["manifest_path"]).parents[2]
        header = root / "vendor/retroflux-libretro-sys/libretro.h"
    config = cargo(root, home, "vendor", "--locked", "vendor")
    (root / ".cargo").mkdir()
    (root / ".cargo/config.toml").write_bytes(config)
    packages = json.loads(cargo(root, root.parent / "empty", *metadata, "--frozen"))["packages"]
    if {(p["name"], p["version"], p["source"]) for p in packages} != ids:
        raise ValueError("offline resolution differs from Cargo.lock")
    if header.read_bytes() != git(repo, "show", f"{revision}:{HEADER}"):
        raise ValueError("libretro.h differs from pinned source")
    sdk = root / "notices/retroflux"
    sdk.mkdir(parents=True)
    (sdk / "LICENSE").write_bytes(git(repo, "show", f"{revision}:LICENSE"))
    notices(root, packages)


def rebuild(product, profiled=False):
    intro = """From this directory with Rust 1.99.0 and a native C/C++ toolchain installed.
Use a clean Cargo environment. No network or Git checkout is needed.
The public commit is in REVISION; see notices/DEPENDENCIES.txt and vendor/ for terms.

"""
    if product == "retroflux":
        return intro + """Desktop (Linux also requires pkg-config, ALSA and libudev development files):
cargo build --frozen --release -p retroflux -p retroflux-lab -p retroflux-pulse-libretro
"""
    build = f"cargo build --frozen --release --lib -p {product}-libretro"
    if profiled:
        # The recipe's build tool goes with the source that needs it.
        build = PGO_BUILD
        intro += """Use Python 3.12+ for the commands below. Each prints the library path.
Targets use libretro/pgo-<target>.txt.gz if present, otherwise libretro/pgo.txt.gz.
x86_64-unknown-linux-gnu accepts only the shared libretro/pgo.txt.gz.
Profiled builds need `rustup component add llvm-tools`. Targets without either
profile use the ordinary release build.

"""
    return intro + f"""Desktop:
{build}

Linux ARM 32-bit ARMv7 hard-float (Rust armv7-unknown-linux-gnueabihf, Clang, LLD, llvm-ar):
Set MIYOO_SDK to the absolute path of the extracted LessUI Miyoo Mini SDK
(see tools/miyoo-build.sh sdk in the Retroflux packaging revision).
sysroot="$MIYOO_SDK/arm-linux-gnueabihf/libc"
export CC_armv7_unknown_linux_gnueabihf=clang AR_armv7_unknown_linux_gnueabihf=llvm-ar
export CFLAGS_armv7_unknown_linux_gnueabihf="--sysroot=$sysroot -mcpu=cortex-a7"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=clang
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUSTFLAGS="-Ctarget-cpu=cortex-a7 -Cstrip=symbols -Clink-arg=--target=arm-linux-gnueabihf -Clink-arg=--sysroot=$sysroot -Clink-arg=--gcc-toolchain=$MIYOO_SDK -Clink-arg=-fuse-ld=lld"
{build} --target armv7-unknown-linux-gnueabihf

Android ARM64 (Linux x86-64, Android NDK, Rust aarch64-linux-android target preinstalled):
tools="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CC_aarch64_linux_android="$tools/aarch64-linux-android24-clang"
export AR_aarch64_linux_android="$tools/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="{ANDROID_RUSTFLAGS}"
{build} --target aarch64-linux-android
"""


def pgo_enabled(root, product, use_pgo):
    if not use_pgo or product == "retroflux":
        return False
    if not pgo.profiled(root):
        raise ValueError("--pgo requested but no play profile found in libretro/")
    return True


def add_instructions(root, product, use_pgo=False):
    profiled = pgo_enabled(root, product, use_pgo)
    if profiled:
        (root / "pgo").mkdir()
        for tool in ("pgo.py", "rust_symbols.py"):
            (root / "pgo" / tool).write_bytes(Path(__file__).with_name(tool).read_bytes())
    (root / "REBUILD.txt").write_text(rebuild(product, profiled), encoding="utf-8")


def pack(root, archive, source):
    forbidden = [str(p).encode() + b"/" for p in (source, source.resolve(), root.parent)]
    if len(Path.home().parts) > 2:
        forbidden.append(str(Path.home()).encode() + b"/")
    with archive.open("xb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0, compresslevel=6) as gz:
        with tarfile.open(fileobj=gz, mode="w|") as tar:
            for path in sorted(root.rglob("*")):
                if path.is_dir() and not path.is_symlink():
                    continue
                if path.is_symlink() or not path.is_file():
                    raise ValueError("expected regular source file")
                if path.stat().st_size > 100 * 1024 * 1024:
                    raise ValueError("unexpectedly large source file")
                data = path.read_bytes()
                scan = data
                if path == root / "vendor/bzip2/.github/workflows/main.yml":
                    # bzip2 0.6.1 names the hosted runner's public Wasmtime binary.
                    # Exclude only that command from the scan, never change the vendored bytes.
                    wasmtime = b"/home/" + b"runner/.wasmtime/bin/wasmtime"
                    scan = re.sub(re.escape(wasmtime) + rb'(?=[\s"]|$)', b"", data)
                if (any(key in scan for key in forbidden)
                        or not path.is_relative_to(root / "vendor") and re.search(rb"/(Users|home)/[^/\s]+/", data)):
                    raise ValueError("private path in source archive")
                info = tarfile.TarInfo(path.relative_to(root.parent).as_posix())
                info.size = len(data)
                info.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
                tar.addfile(info, io.BytesIO(data))


def build(source, output, product, version, use_pgo=False):
    if product not in PRODUCTS or not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", version):
        raise ValueError("expected a known product and stable version")
    if not all(p.is_absolute() and p.is_dir() for p in (source, output)):
        raise ValueError("source and output must be absolute existing directories")
    name = f"{product}-{version}"
    archive = output / f"{name}-source-vendored.tar.gz"
    if archive.exists():
        raise ValueError("archive already exists")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve() / name
        root.mkdir()
        revision = export(source, root, version, product)
        required = release_notices.required(root, product)
        if not all((root / file).read_bytes().strip() for file in required):
            raise ValueError("missing product notice")
        add_instructions(root, product, use_pgo)
        vendor(source, root, product, version, revision)
        release_notices.collect(root, product)
        with tempfile.TemporaryDirectory(dir=output) as staging:
            candidate = Path(staging) / archive.name
            pack(root, candidate, source)
            os.link(candidate, archive)
    return archive


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--product", choices=PRODUCTS, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--pgo", dest="use_pgo", action="store_true", help="package core play-profile rebuild tools")
    try:
        print(build(**vars(parser.parse_args())))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))
