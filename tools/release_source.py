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

import release_notices
from package_core import ANDROID_RUSTFLAGS


# Releasing a standalone core does not authorize it as a frontend dependency.
GIT_PRODUCTS = ("retroflux", "retroflux-nes", "retroflux-snes", "retroflux-gb", "retroflux-gba",
                "retroflux-psx", "retroflux-md", "retroflux-genesis", "retroflux-p8",
                "retroflux-pico")
PRODUCTS = (*GIT_PRODUCTS, "retroflux-dc", "retroflux-ng")
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
GIT = re.compile(r"git\+https://github\.com/nchapman/(retroflux(?:-[a-z][a-z0-9]*)?)\.git\?rev=([a-f0-9]{40})#\2")
PRIVATE_SUFFIXES = {".sav", ".srm", ".rtc", ".prev", ".auto", ".rfr", ".rfm", ".rft", ".gb", ".gbc", ".gba", ".nes", ".sfc",
                    ".smc", ".chd", ".cue", ".iso", ".bin", ".rom", ".zip", ".7z", ".zst", ".pem", ".key"}
HEADER = "crates/retroflux-libretro-sys/libretro.h"
# These crates omit the repository license from their crates.io packages. Use
# the commit recorded in the checksummed .cargo_vcs_info.json, never HEAD.
EXTRA = {
    **{f"librashader-{part}": (
        "SnowflakePowered/librashader", "LICENSE.md",
        "69c15395f33bc9ce8e1d8b6cef42b7e49cdec4c6f5233d4b9cfc4bfa335f97f9",
    ) for part in ("common", "pack", "preprocess", "presets", "reflect")},
    **{f"rusty_h264-{part}": (
        "remade-with-rust/rusty_h264", "LICENSE",
        "238db9d6a751f2ba7d6e33edf4a6131d95bc80f3d0f6dadb35e4589956108381",
    ) for part in ("common", "decoder")},
    "chd": ("SnowflakePowered/chd-rs", "LICENSE.md", "5e43cc088d55f3740675ae6cb74f1fb69c62958ff6c3ac043ae649281785e788"),
    "harfrust": ("harfbuzz/harfrust", "LICENSE", "3a7c3f0b887abb7c638faf022d29257418458614c6724b120ceeffb279f9c7d2"),
    "rsqlite-vfs": ("Spxg/sqlite-wasm-rs", "LICENSE", "e1c1975c3474cce31722836f101a40ffaf1cc784e4d2f38ce3e77b9712934e78"),
    "sdl2-sys": ("rust-sdl2/rust-sdl2", "LICENSE", "df7af208e28b219a02bfa6efb733ed70c96b35e13aa09064c3c999919790dd4c"),
    "taffy": ("DioxusLabs/taffy", "LICENSE", "f97daf1a0124413dccf399a4e6626b4b74acd05282f80b6d64ac82225650b77a"),
}


def git(repo, *args):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=repo, timeout=120,
                                   env=dict(env, GIT_NO_REPLACE_OBJECTS="1", GIT_NO_LAZY_FETCH="1"))


def export(source, root, version, product):
    revision = git(source, "rev-parse", "HEAD").decode().strip()
    if (git(source, "rev-parse", "--show-prefix").strip()
            or git(source, "rev-parse", f"refs/tags/v{version}^{{commit}}").decode().strip() != revision
            or git(source, "status", "--porcelain", "--ignore-submodules=none", "--untracked-files=normal")):
        raise ValueError(f"expected a clean worktree root at v{version}")
    archive_tree(source, root, revision, product)
    return revision


def private_input(item):
    path = Path(item.name.lower())
    # The frontend's Rust test module shares a name with the user save folder.
    module = Path("crates/retroflux-frontend/src/playback/worker/saves")
    if (item.isdir() and path == module) or (item.isfile() and path == module / "tests.rs"):
        return False
    return (bool(set(path.parts) & {".cargo", ".gitmodules", ".retroflux", "firmware", "roms", "saves", "states", "recordings"})
            or path.name.startswith(".env") and path.name != ".env.example"
            or path.name.endswith(".local.toml")
            or path.suffix in PRIVATE_SUFFIXES or path.suffix.startswith(".state"))


def archive_tree(source, root, revision, product):
    archive = root.parent / "source.tar"
    git(source, "archive", "--format=tar", f"--output={archive}", revision)
    with tarfile.open(archive) as tar:
        for item in tar:
            path = Path(item.name.lower())
            if product in ("retroflux-dc", "retroflux-ng") and (
                    path.parts[0] in {"private", "cores", ".pi"} or path.name in {"lock.json", "review.json"}
                    or path.suffix in {".dylib", ".dll", ".so", ".gdi", ".cdi", ".vmu", ".vms", ".raw", ".nv", ".nvram", ".fs"}):
                raise ValueError("unexpected private or generated release input")
            if (not (item.isfile() or item.isdir()) or private_input(item)
                    or path.parts[0] in {"vendor", "target", "notices", "revision", "rebuild.txt", "sdk", "source.tar"}):
                raise ValueError("unexpected private or generated release input")
            tar.extract(item, root, filter="data")
    (root / "REVISION").write_text(revision + "\n", encoding="ascii")
    archive.unlink()


def cargo(root, home, *args):
    # No global Cargo patches, path overrides, credentials or warm caches.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "GIT_"))}
    env.update(CARGO_HOME=str(home), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return subprocess.check_output(["cargo", *args], cwd=root, env=env, timeout=900)


def lock_ids(root):
    packages = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    return {(p["name"], p["version"], p.get("source")) for p in packages}


def sdk_source(ids):
    pins = {source for name, _, source in ids if name == "retroflux-sdk" and source}
    if len(pins) > 1:
        raise ValueError("expected one SDK pin")
    return next(iter(pins), None)


def locked(root, product, version):
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    if (manifest["workspace"]["package"]["version"] != version
            or manifest.get("package", {}).get("name", "retroflux") != product):
        raise ValueError("unexpected workspace product or version")
    ids = lock_ids(root)
    sdk = sdk_source(ids)
    expected = ("retroflux-sdk",) if product == "retroflux" else ("retroflux", "retroflux-sdk")
    for name, _, source in ids:
        if not source or source == REGISTRY:
            continue
        pin = GIT.fullmatch(source)
        if pin and not sdk and product == "retroflux" and pin[1] == name and name in GIT_PRODUCTS[1:]:
            continue  # Historical monorepo tags with independent pinned cores.
        if not pin or pin[1] not in expected or source != sdk:
            raise ValueError(f"unexpected or unpinned dependency: {name}")
    if sdk == REGISTRY:
        raise ValueError("expected one SDK pin")
    if product == "retroflux":
        required = (product,) if sdk else (product, "retroflux-lab", "retroflux-pulse-libretro")
    else:
        if not sdk:
            raise ValueError("expected one SDK pin")
        required = (product, product + "-libretro")
    if any((name, version, None) not in ids for name in required):
        raise ValueError("product or version does not match lockfile")
    return ids


def sdk_checkout(packages, source):
    pin = GIT.fullmatch(source)
    matches = [p for p in packages if p["name"] == "retroflux-sdk" and p["source"] == source]
    if not pin or pin[1] not in ("retroflux", "retroflux-sdk") or len(matches) != 1:
        raise ValueError("expected a pinned Git SDK")
    return Path(matches[0]["manifest_path"]).parents[2], pin[2]


def export_sdk(repo, revision, root):
    # Lab embeds files outside its crate. Export the workspace, not just Cargo's
    # vendored player dependencies, and retain its independent lock and version.
    root.mkdir()
    archive_tree(repo, root, revision, "retroflux-sdk")
    if not (root / "LICENSE").read_bytes().strip():
        raise ValueError("missing SDK license")
    ids = lock_ids(root)
    version = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    if (any(source not in (None, REGISTRY) for _, _, source in ids)
            or any((name, version, None) not in ids for name in ("retroflux-lab", "retroflux-pulse-libretro"))):
        raise ValueError("unexpected SDK workspace lock")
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
        if any(p.name.upper().startswith(("LICENSE", "LICENCE", "UNLICENSE", "COPYING")) for p in path.iterdir()):
            notice = f"vendor/{path.name}"
        elif (pin := GIT.fullmatch(package["source"])) and pin[1] in ("retroflux", "retroflux-sdk"):
            notice = "notices/retroflux/LICENSE"
        elif (package["source"] == REGISTRY and license_id == "MIT"
              and (name, package.get("version")) in {("stats_alloc", "0.1.10"), ("vec_extract_if_polyfill", "0.1.0")}):
            # Neither the crate nor its upstream revision includes a license file.
            notice = f"notices/LICENSE-{name}"
            (root / notice).write_bytes(Path(__file__).with_name(f"LICENSE-{name}").read_bytes())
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
    workspaces = [(root, ids)]
    sync = []
    sdk = sdk_source(ids)
    if sdk:
        packages = json.loads(cargo(root, home, *metadata, "--locked"))["packages"]
        repo, revision = sdk_checkout(packages, sdk)
        header = root / "vendor/retroflux-libretro-sys/libretro.h"
        if product == "retroflux":
            workspaces.append((root / "sdk", export_sdk(repo, revision, root / "sdk")))
            sync = ["--sync", "sdk/Cargo.toml"]
    else:
        repo, header = source, root / HEADER
    config = cargo(root, home, "vendor", "--locked", *sync, "vendor")
    (root / ".cargo").mkdir()
    (root / ".cargo/config.toml").write_bytes(config)
    inventory = {}
    for workspace, expected in workspaces:
        packages = json.loads(cargo(workspace, root.parent / "empty", *metadata, "--frozen"))["packages"]
        actual = {(p["name"], p["version"], p["source"]): p for p in packages}
        if actual.keys() != expected:
            raise ValueError("offline resolution differs from Cargo.lock")
        inventory.update(actual)
    if header.read_bytes() != git(repo, "show", f"{revision}:{HEADER}"):
        raise ValueError("libretro.h differs from pinned source")
    sdk = root / "notices/retroflux"
    sdk.mkdir(parents=True)
    (sdk / "LICENSE").write_bytes(git(repo, "show", f"{revision}:LICENSE"))
    notices(root, inventory.values())


def rebuild(product, *, split=False):
    intro = """From this directory with Rust 1.99.0 and a native C/C++ toolchain installed.
Use a clean Cargo environment. No network or Git checkout is needed.
The public commit is in REVISION; see notices/DEPENDENCIES.txt and vendor/ for terms.

"""
    if product == "retroflux":
        intro += "Desktop (Linux also requires pkg-config, ALSA and libudev development files):\n"
        if split:
            return intro + """Lab and Pulse use the SDK commit in sdk/REVISION.
cargo build --frozen --release -p retroflux
cargo build --frozen --release --manifest-path sdk/Cargo.toml --target-dir target -p retroflux-lab -p retroflux-pulse-libretro
"""
        return intro + "cargo build --frozen --release -p retroflux -p retroflux-lab -p retroflux-pulse-libretro\n"
    build = f"cargo build --frozen --release --lib -p {product}-libretro"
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


def add_instructions(root, product):
    instructions = rebuild(product, split=(root / "sdk").is_dir())
    (root / "REBUILD.txt").write_text(instructions, encoding="utf-8")


def source_scan(path, data):
    # The macOS launcher tests home abbreviation using this literal. Suppress
    # only the assertion for the generic path scan, never an actual local root.
    if path.parts[-5:] == ("apps", "retroflux", "src", "launcher", "installation.rs"):
        fixture = b'assert_eq!(show("/Users/' + b'me/Retroflux"), "~/Retroflux");'
        return data.replace(fixture, b"")
    return data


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
                        or not path.is_relative_to(root / "vendor")
                        and re.search(rb"/(Users|home)/[^/\s]+/", source_scan(path, data))):
                    raise ValueError("private path in source archive")
                info = tarfile.TarInfo(path.relative_to(root.parent).as_posix())
                info.size = len(data)
                info.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
                tar.addfile(info, io.BytesIO(data))


def build(source, output, product, version):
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
        vendor(source, root, product, version, revision)
        add_instructions(root, product)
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
    parser.add_argument("--product", choices=("retroflux",), required=True)
    parser.add_argument("--version", required=True)
    try:
        print(build(**vars(parser.parse_args())))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.error(str(error))
