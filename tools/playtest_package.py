"""Prepare a private desktop playtest from pinned Git trees or verified offline source."""

import argparse
import gzip
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

import build_binaries as desktop
import release_source
from package_core import digest, metadata, sums


VERSION = "0.2.0"
PRODUCT = f"retroflux-{VERSION}"
ARCHIVE = f"{PRODUCT}-source-vendored.tar.gz"
PROJECTS = ("retroflux", "gb", "gba", "nes", "snes", "psx")
RUST = "1.99.0"
PIN = re.compile(r"[0-9a-f]{40}")
USER_PATH = re.compile(rb"/(?:Users|home)/(?!build/)[^/\s]+/|[A-Za-z]:[\\/]Users[\\/]", re.I)
DEPENDENCY = re.compile(
    r'^(retroflux-[a-z-]+) = \{ git = "https://github\.com/nchapman/retroflux(?:-sdk)?\.git", '
    r'rev = "[a-f0-9]{40}"', re.MULTILINE)


def projects(commits):
    if commits.keys() != set(PROJECTS):
        raise ValueError("need exactly retroflux, gb, gba, nes, snes, psx")
    if not all(PIN.fullmatch(value) for value in commits.values()):
        raise ValueError("expected full lowercase Git commit IDs")
    return list(PROJECTS)


def git(repo, *args):
    return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=repo,
                                   env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_NO_REPLACE_OBJECTS="1"),
                                   timeout=120)


def check_pin(repo, revision):
    if (git(repo, "rev-parse", "--show-prefix").strip()
            or git(repo, "rev-parse", "HEAD").decode().strip() != revision):
        raise ValueError("expected worktree root at the requested commit")
    if git(repo, "status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=none"):
        raise ValueError("expected clean Git worktree")


def unpack(archive, dest, *, checkout=False):
    with tarfile.open(archive) as tar:
        for item in tar:
            if not (item.isfile() or item.isdir()):
                raise ValueError("links and special files are not release inputs")
            if checkout and release_source.private_input(item):
                raise ValueError("unexpected private or generated release input")
            tar.extract(item, dest, filter="data")


def redirect(manifest, name, sdk="retroflux"):
    # Retain features and optional/default-features flags on each dependency.
    def local(match):
        crate = match[1]
        return f'{crate} = {{ path = "../{sdk}/crates/{crate}"'

    text, count = DEPENDENCY.subn(local, manifest.read_text(encoding="utf-8"))
    if not count or re.search(r'\bgit\s*=', text):
        raise ValueError(f"unsupported Git dependency in {name}")
    manifest.write_bytes(text.encode())


def locked(src):
    data = tomllib.loads((src / "Cargo.lock").read_text(encoding="utf-8"))
    return {(p["name"], p["version"], p["source"], p.get("checksum"))
            for p in data["package"] if "source" in p}


def vendor(root, names):
    player = root / "retroflux"
    source = release_source.sdk_source(release_source.lock_ids(player))
    sdk = "retroflux"
    sync = []
    if source:
        # Resolve only the player's locked checkout from the local cache. The
        # selected private core trees may still point at the pre-split repo.
        release_source.locked(player, "retroflux", VERSION)
        packages = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version=1", "--frozen"], cwd=player, timeout=300))["packages"]
        repo, revision = release_source.sdk_checkout(packages, source)
        sdk = "retroflux/sdk"
        release_source.export_sdk(repo, revision, root / sdk)
        sync.extend(["--sync", f"{sdk}/Cargo.toml"])
    approved = set().union(*(locked(root / name) for name in {*names, sdk}))
    for name in names:
        if name == "retroflux":
            if source:
                continue  # Already checked with --frozen; preserve the player's Git lock.
        else:
            sync.extend(["--sync", f"{name}/Cargo.toml"])
            redirect(root / name / "Cargo.toml", name, sdk)
        # Only path/source identities may change; don't regenerate locks from the local index.
        src = root / name
        subprocess.run(["cargo", "metadata", "--format-version=1", "--offline"], cwd=src,
                       stdout=subprocess.DEVNULL, timeout=300, check=True)
        for package in locked(src):
            if package not in approved or package[2] != release_source.REGISTRY:
                raise ValueError(f"unexpected dependency after path substitution: {package[0]}")
    config = subprocess.check_output(["cargo", "vendor", "--frozen", "--manifest-path", "retroflux/Cargo.toml",
                                      *sync, "vendor"], cwd=root, timeout=900)
    (root / ".cargo").mkdir()
    (root / ".cargo/config.toml").write_bytes(config.replace(b"\r\n", b"\n"))
    if source:
        if (root / "vendor/retroflux-libretro-sys/libretro.h").read_bytes() != (root / sdk / release_source.HEADER).read_bytes():
            raise ValueError("libretro.h differs from pinned SDK")
        return revision


def private_paths(*roots):
    paths = {str(p) for root in (Path.home(), *roots) for p in (root.absolute(), root.resolve())}
    return {v.encode(enc) for p in paths for v in (p, p.replace("\\", "/"))
            for enc in ("utf-8", "utf-16le")}


def inspect(path, forbidden, *, third_party=False):
    if path.is_symlink() or not path.is_file():
        raise ValueError("expected regular file")
    data = path.read_bytes()
    if any(key in data for key in forbidden) or (not third_party and USER_PATH.search(release_source.source_scan(path, data))):
        raise ValueError(f"private path in {path.name}")


def pack(root, archive, forbidden):
    with archive.open("xb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0, compresslevel=6) as gz:
        with tarfile.open(fileobj=gz, mode="w|") as tar:
            for path in sorted(root.rglob("*"), key=lambda p: p.as_posix()):
                if path.is_dir() and not path.is_symlink():
                    continue
                relative = path.relative_to(root)
                inspect(path, forbidden, third_party=relative.parts[0] == "vendor")
                info = tarfile.TarInfo(f"{PRODUCT}/{relative.as_posix()}")
                info.size = path.stat().st_size
                info.mode = 0o755 if path.stat().st_mode & 0o111 else 0o644
                with path.open("rb") as stream:
                    tar.addfile(info, stream)


def workspace_versions(root, names):
    versions = {}
    for name in names:
        manifest = tomllib.loads((root / name / "Cargo.toml").read_text(encoding="utf-8"))
        versions[name] = manifest["workspace"]["package"]["version"]
    if versions["retroflux"] != VERSION:
        raise ValueError(f"expected Retroflux workspace version {VERSION}")
    return versions


def prepare(pins, archive, work):
    repos = {name: Path(repo).resolve() for name, _, repo in pins}
    commits = {name: revision for name, revision, _ in pins}
    if len(commits) != len(pins):
        raise ValueError("duplicate project pin")
    names = projects(commits)
    for name in names:
        try:
            check_pin(repos[name], commits[name])
        except ValueError as error:
            raise ValueError(f"{name}: {error}") from error
    root = work / "export"
    for name in names:
        src = root / name
        src.mkdir(parents=True)
        snapshot = work / "tree.tar"
        git(repos[name], "archive", "--format=tar", f"--output={snapshot}", commits[name])
        unpack(snapshot, src, checkout=True)
        snapshot.unlink()
    versions = workspace_versions(root, names)
    sdk_revision = vendor(root, names)
    record = {"version": VERSION, "rust": RUST, "commits": commits, "workspace_versions": versions,
              "layout": "libretro"}
    frontend = "From retroflux/: cargo build --release --frozen -p retroflux"
    if sdk_revision:
        record["sdk_revision"] = sdk_revision
        frontend += "\nFrom retroflux/: cargo build --release --frozen --manifest-path sdk/Cargo.toml --target-dir target"
    (root / "SOURCE.json").write_bytes((json.dumps(record, sort_keys=True, indent=2) + "\n").encode())
    (root / "REBUILD.txt").write_bytes((
        f"Private {VERSION}. Rust {RUST}, desktop prerequisites in retroflux/docs/releases.md.\n"
        "Core SDK dependencies use the SDK in the pinned retroflux/ tree (see SOURCE.json).\n"
        "Extract into a fresh directory. Set CARGO_HOME and CARGO_TARGET_DIR to new empty directories.\n"
        f"{frontend} -p retroflux-lab -p retroflux-pulse-libretro\n"
        + "".join(f"From {n}/: cargo build --release --frozen -p retroflux-{n}-libretro\n" for n in names[1:])
    ).encode())
    pack(root, archive, private_paths(work, *repos.values()))
    shutil.rmtree(root)


def notices(root, names, dest):
    for name in [*names, "vendor"]:
        src = root / name
        for path in src.rglob("*"):
            if path.is_file() and (path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "OFL."))
                                   or path.name == "libretro.h"):
                out = dest / name / path.relative_to(src)
                out.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, out)
        if name != "vendor" and not any(p.name.startswith(("LICENSE", "COPYING")) for p in src.iterdir() if p.is_file()):
            raise ValueError(f"missing license for {name}")


def toolchain():
    info = subprocess.check_output(["rustc", "-vV"], text=True, timeout=30).splitlines()
    host = next((line[6:] for line in info if line.startswith("host: ")), None)
    if host not in desktop.HOSTS or f"release: {RUST}" not in info:
        raise ValueError(f"expected Rust {RUST} on a supported desktop host")
    return host


def rebuild(archive, stage, work, host):
    target = desktop.HOSTS[host]
    unpack(archive, work / "build")
    root = work / "build" / PRODUCT
    record = json.loads((root / "SOURCE.json").read_bytes())
    if record["version"] != VERSION or record["rust"] != RUST:
        raise ValueError("wrong source version")
    names = projects(record["commits"])
    versions = workspace_versions(root, names)
    if versions != record["workspace_versions"]:
        raise ValueError("workspace versions do not match source metadata")
    if record.get("layout") != "libretro":
        raise ValueError("expected a libretro playtest archive")
    sdk = root / "retroflux/sdk"
    if sdk.is_dir() or "sdk_revision" in record:
        if (sdk / "REVISION").read_text(encoding="ascii").strip() != record.get("sdk_revision"):
            raise ValueError("wrong SDK revision")
        if not (sdk / "LICENSE").read_bytes().strip():
            raise ValueError("missing SDK license")
    out = stage / target
    out.mkdir()
    notices(root, names, out / "notices")
    env = desktop.build_env(work)
    home = work / "cargo"
    home.mkdir()
    src = root / "retroflux"
    env.update(CARGO_HOME=str(home), CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(src / "target"))
    if host.endswith("msvc"):
        env["CARGO_ENCODED_RUSTFLAGS"] += "\x1f-Clink-arg=/PDBALTPATH:%_PDB%"
    probes = work / "probes"
    probes.mkdir()
    folder = out / "Cores"
    folder.mkdir()
    lab = desktop.frontend(src, out, host, env, probes, cores=folder, frozen=True)
    for name in names[1:]:
        project = root / name
        stem = f"retroflux_{name}_libretro"
        desktop.run("cargo", "build", "--frozen", "--release", "--target", host,
                    "--lib", "-p", f"retroflux-{name}-libretro", cwd=project, env=env)
        core = desktop.library(src / "target" / host / "release", stem, folder, target)
        desktop.run(lab, "core-info", "--core", core, "--metadata", "libretro/core-info.toml",
                    "--output-dir", folder, cwd=project)
        path = folder / f"{stem}.info"
        if name == "psx":  # The historical validator only accepts firmware_count = 0.
            fields = tomllib.loads(path.read_text(encoding="utf-8"))
            if (fields["corename"] != "retroflux-psx" or fields["display_version"] != versions[name]
                    or fields["license"] != "GPL-2.0-or-later" or fields["firmware_count"] != 1
                    or fields["firmware0_path"] != "scph5501.bin" or fields["firmware0_opt"] != "false"):
                raise ValueError("unexpected PSX version or firmware metadata")
        else:
            data = metadata(path, f"retroflux_{name}", versions[name])
            if tomllib.loads(data.decode())["license"] != "GPL-2.0-only":
                raise ValueError(f"unexpected {name} license")
            rom = desktop.cartridge(project, name, probes, env)
            desktop.probe(out, core, probes, rom)
    if target == "macos-arm64":
        for path in [lab, out / "retroflux", *out.rglob("*.dylib")]:
            desktop.run("codesign", "--verify", "--strict", path, cwd=out)
    record.update(target=target, source_sha256=digest(archive),
                  checks="Pulse, GB, GBA, NES, SNES: Lab conformance + 60 headless frames; PSX: header and metadata only")
    (out / "BUILD.json").write_bytes((json.dumps(record, indent=2) + "\n").encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--pin", nargs=3, action="append", metavar=("PROJECT", "COMMIT", "WORKTREE"))
    inputs.add_argument("--source", type=Path, help="rebuild an existing trusted vendored archive")
    parser.add_argument("--sha256", help="required trusted digest with --source")
    parser.add_argument("--source-only", action="store_true", help="stop after preparing vendored source")
    parser.add_argument("--output", required=True, type=Path, help="new private staging directory")
    args = parser.parse_args()
    if bool(args.source) != bool(args.sha256) or args.source and args.source_only:
        parser.error("use --source with --sha256 and without --source-only")
    out = args.output.absolute()
    if out.exists() or out.is_symlink():
        parser.error("choose a new --output directory")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        stage = work / PRODUCT
        stage.mkdir(mode=0o700)
        archive = stage / ARCHIVE
        if args.source:
            shutil.copyfile(args.source, archive)
            if digest(archive) != args.sha256:
                parser.error("source checksum mismatch")
        host = toolchain()
        if args.pin:
            prepare(args.pin, archive, work)
        if not args.source_only:
            rebuild(archive, stage, work, host)
        hashes = {}
        forbidden = private_paths(work, out)
        for path in stage.rglob("*"):
            if path.is_file():
                if path != archive:
                    inspect(path, forbidden, third_party="vendor" in path.relative_to(stage).parts)
                hashes[path.relative_to(stage).as_posix()] = digest(path)
        (stage / "SHA256SUMS").write_bytes(sums(hashes))
        out.mkdir(mode=0o700, parents=True)
        shutil.copytree(stage, out / PRODUCT)
        print(f"Private playtest only: {out / PRODUCT}\n{hashes[ARCHIVE]}  {ARCHIVE}")


if __name__ == "__main__":
    main()
