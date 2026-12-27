# SPDX-License-Identifier: MIT
"""Build a libretro core around a recorded play profile.

`record` replays the core's frozen suites and writes libretro/pgo.txt.gz.
`build` uses it for any target, and `check` measures how much of it still
matches the source. Release packaging calls `rustflags`.

Run from a core's checkout. See docs/pgo.md in the Retroflux repository.
"""

import argparse
from collections import defaultdict
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zlib

import rust_symbols


PROFILE = Path("libretro/pgo.txt.gz")
MAX_PROFILE_BYTES = 32 * 1024**2
HEADER = "# IR level Instrumentation Flag\n:ir\n"
# Local functions carry their module: the crate and its ID in hexadecimal.
MODULE = re.compile(r"([A-Za-z0-9_]+)\.([0-9a-f]{1,16})(-cgu\.0;)")
# Nearly every crate in the profile should be in the build that uses it.
NAMED = 0.9
# Below this the source has changed too much. x86-64 builds start from 85% of a
# profile recorded on ARM, because vector code differs.
CURRENT = {"aarch64": 0.9}
CURRENT_ELSEWHERE = 0.75
CURRENT_OWN = 0.9
# Releases check the shared profile here, so this target always uses it.
SHARED_ONLY = "x86_64-unknown-linux-gnu"
# What stands in for an ID in the stored profile. The standard library has its
# own copies of some crates that cores also use, such as hashbrown.
DEPENDENCY, STANDARD = 0, 1


def rename(line, crate_id):
    """Replace every crate ID in one line of a text profile."""
    line = MODULE.sub(lambda m: f"{m[1]}.{crate_id(m[1], int(m[2], 16)):016x}{m[3]}", line)
    return rust_symbols.SYMBOL.sub(lambda m: rust_symbols.rename(m[0], crate_id), line)


def crates(line):
    found = {(m[1], int(m[2], 16)) for m in MODULE.finditer(line)}
    for match in rust_symbols.SYMBOL.finditer(line):
        found |= rust_symbols.crates(match[0])
    return found


def functions(text):
    """Split a text profile into {name: lines after the name}."""
    if not text.startswith(HEADER):
        raise ValueError("expected an LLVM IR text profile")
    found = {}
    for block in text.removeprefix(HEADER).split("\n\n"):
        name, _, body = block.strip("\n").partition("\n")
        if name:
            if name in found:
                raise ValueError(f"profile lists a function twice: {name}")
            found[name] = body
    return found


def identity(body):
    """The hash of a function's branches, and how often they ran."""
    lines = body.split("\n")
    if lines[:5:2] != ["# Func Hash:", "# Num Counters:", "# Counter Values:"]:
        raise ValueError("unexpected text profile layout")

    def number(value):
        if not (value.isascii() and value.isdecimal() and len(value) <= 20 and int(value) < 2**64):
            raise ValueError("expected an unsigned 64-bit number in the text profile")
        return int(value)

    branches, size = number(lines[1]), number(lines[3])
    if not 1 <= size <= len(lines) - 5:
        raise ValueError("missing or invalid counter values in the text profile")
    # LLVM may append indirect call targets after the declared counters.
    return branches, sum(map(number, lines[5:5 + size]))


def neutral(text, standard):
    """Remove crate IDs. Leave out what can't be matched to a later build.

    `standard` holds the (name, ID) pairs of the standard library's crates.
    """
    def origin(name, number):
        return STANDARD if (name, number) in standard else DEPENDENCY

    ids = defaultdict(set)
    parsed = {}
    for name, body in functions(text).items():
        try:
            for crate in set().union(*map(crates, [name, *body.split("\n")])):
                ids[crate[0], origin(*crate)].add(crate[1])
            parsed[name] = body
        except ValueError:
            continue
    # Two versions of a crate have the same name, so neither can be told apart.
    repeated = {crate for crate, found in ids.items() if len(found) > 1}

    def strip(name, number):
        crate = name, origin(name, number)
        if crate in repeated:
            raise ValueError("ambiguous crate")
        return crate[1]

    blocks = {}
    for name, body in parsed.items():
        try:
            blocks[rename(name, strip)] = "\n".join(rename(line, strip) for line in body.split("\n"))
        except ValueError:
            continue
    found = "".join(f"{name}\n{blocks[name]}\n\n" for name in sorted(blocks))
    if "/" in found or "\\" in found:
        raise ValueError("profile contains a path")
    return HEADER + found


def translate(text, ids):
    """Give a neutral profile one build's crate IDs; return it and its share."""
    def look_up(name, origin):
        if (name, origin) not in ids:
            raise ValueError(f"crate not in this build: {name}")
        return ids[name, origin]

    blocks, kept, total = [], 0, 0
    for name, body in functions(text).items():
        count = identity(body)[1]
        total += count
        try:
            blocks.append("\n".join(rename(line, look_up) for line in [name, *body.split("\n")]))
            kept += count
        except ValueError:
            continue
    return HEADER + "".join(block + "\n\n" for block in blocks), kept / total if total else 0


def share(profile, library):
    """How much of a translated profile's work an instrumented library accepts.

    LLVM stores each function's name hash and branch hash side by side.
    """
    kept = total = 0
    for name, body in functions(profile).items():
        branches, count = identity(body)
        total += count
        key = hashlib.md5(name.encode(), usedforsecurity=False).digest()[:8]
        kept += count if key + branches.to_bytes(8, "little") in library else 0
    return kept / total if total else 0


def llvm(tool):
    root, host = rust()
    path = root / "lib/rustlib" / host / "bin" / (tool + (".exe" if os.name == "nt" else ""))
    if not path.is_file():
        raise ValueError("missing LLVM tools: run `rustup component add llvm-tools`")
    return path


def rust():
    root = subprocess.check_output(["rustc", "--print", "sysroot"], text=True, timeout=30).strip()
    info = subprocess.check_output(["rustc", "-vV"], text=True, timeout=30)
    host = next((line[6:] for line in info.splitlines() if line.startswith("host: ")), None)
    if not host:
        raise ValueError("rustc -vV did not report a host triple")
    return Path(root), host


def product(src):
    manifest = tomllib.loads((src / "Cargo.toml").read_text(encoding="utf-8"))
    name = manifest.get("package", {}).get("name")
    if not name:
        raise ValueError("run from a core workspace with a named root package")
    return name


def profile_env(env):
    # One module per crate keeps symbol names stable. Limit these settings
    # to instrumentation and profile use, not the core's ordinary builds.
    return dict(env, CARGO_PROFILE_RELEASE_LTO="fat", CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1")


def configured(src, env, triple):
    """The flags Cargo would take from the environment, in its own order."""
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        return env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
    if "RUSTFLAGS" in env:
        return env["RUSTFLAGS"].split()
    # Cargo combines matching cfg flags with target-specific environment flags.
    # Ours would replace these. Cargo has no stable way to ask for them.
    home = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
    for folder in [*(parent / ".cargo" for parent in (src, *src.parents)), home]:
        for file in (folder / "config.toml", folder / "config"):
            if file.is_file() and "rustflags" in file.read_text(encoding="utf-8"):
                raise ValueError(f"a play profile can't use the rustflags in {file}: set RUSTFLAGS instead")
    target = f"CARGO_TARGET_{triple.upper().replace('-', '_')}_RUSTFLAGS"
    return env.get(target, env.get("CARGO_BUILD_RUSTFLAGS", "")).split()


def cargo(src, triple, env, flags, target_dir):
    """Build the core's export; return the files that Cargo reports."""
    if flags:
        encoded = [flag for flag in (*configured(src, env, triple), *flags) if flag]
        env = dict(profile_env(env), CARGO_ENCODED_RUSTFLAGS="\x1f".join(encoded))
    command = ["cargo", "build", "--locked", "--release", "--lib", "-p", product(src) + "-libretro",
               "--target", triple, "--message-format=json-render-diagnostics"]
    output = subprocess.run(command, cwd=src, check=True, timeout=2700, stdout=subprocess.PIPE, text=True,
                            env=dict(env, CARGO_TARGET_DIR=str(target_dir))).stdout
    messages = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
    return [Path(file) for m in messages if m["reason"] == "compiler-artifact" for file in m["filenames"]]


def library(files, src):
    stem = product(src).replace("-", "_") + "_libretro"
    names = {f"lib{stem}.so", f"lib{stem}.dylib", f"{stem}.dll"}
    found = [file for file in files if file.name in names]
    if len(found) != 1:
        raise ValueError(f"expected one library for {stem}")
    return found[0]


def symbol_crates(files):
    """Every (name, ID) pair in the symbols of some libraries."""
    found = set()
    for file in files:
        symbols = subprocess.run([llvm("llvm-nm"), "--just-symbol-name", file], timeout=120, text=True,
                                 check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout
        for symbol in rust_symbols.SYMBOL.findall(symbols):
            try:
                found |= rust_symbols.crates(symbol)
            except ValueError:
                continue
    return found


def standard_crates(triple):
    folder = subprocess.check_output(["rustc", "--print", "target-libdir", "--target", triple],
                                     text=True, timeout=30).strip()
    return symbol_crates(Path(folder).glob("*.rlib"))


def crate_ids(src, triple, env, work):
    """Read one target's crate IDs from a quick build without optimization."""
    # Keep the symbols: the core's own library is the only file with its ID.
    files = cargo(src, triple, env, ["-Copt-level=0", "-Cstrip=none"], work / "ids")
    standard = standard_crates(triple)
    # With --target, host build dependencies live outside the core's release directory.
    core = library(files, src)
    rlibs = [file for file in files if file.suffix == ".rlib" and file.is_relative_to(core.parent)]
    built = symbol_crates([*rlibs, core])
    seen = defaultdict(set)
    for name, number in standard:
        seen[name, STANDARD].add(number)
    for name, number in built - standard:
        seen[name, DEPENDENCY].add(number)
    return {crate: next(iter(found)) for crate, found in seen.items() if len(found) == 1}


def profile_path(src, triple):
    """A target's own profile if it has one, or else the shared one."""
    own = src / own_profile(triple)
    if not own.exists():
        return src / PROFILE
    if triple == SHARED_ONLY:
        raise ValueError(f"{triple} always uses the shared profile: remove {own_profile(triple)}")
    return own


def own_profile(triple):
    return PROFILE.with_name(f"pgo-{triple}.txt.gz")


def profiled(src):
    return any(src.glob("libretro/pgo*.txt.gz"))


def renew(src, triple):
    if (src / own_profile(triple)).exists():
        return f"replace {own_profile(triple)} with `pgo.py instrument` and `pgo.py import`"
    return "run `pgo.py record` (starter: `mise run pgo:record`)"


def stored(src, triple, env, work):
    """The core's profile in one target's names, and the share that has one."""
    path = profile_path(src, triple)
    try:
        with gzip.open(path, "rb") as archive:
            data = archive.read(MAX_PROFILE_BYTES + 1)
        if len(data) > MAX_PROFILE_BYTES:
            raise ValueError(f"play profile {path.name} is too large (over {MAX_PROFILE_BYTES} bytes uncompressed)")
        text = data.decode()
    except (gzip.BadGzipFile, EOFError, zlib.error, UnicodeDecodeError) as error:
        raise ValueError(f"invalid play profile {path.name}: {error}") from error
    return translate(text, crate_ids(src, triple, env, work))


def rustflags(src, triple, env, work):
    """Compiler flags that apply the core's profile, or none without one."""
    if not profile_path(src, triple).exists():
        return []
    text, kept = stored(src, triple, env, work)
    if kept < NAMED:
        raise ValueError(f"only {kept:.0%} of the play profile's work is named in {triple}: "
                         + renew(src, triple))
    source, merged = work / f"{triple}.txt", work / f"{triple}.profdata"
    source.write_text(text, encoding="utf-8", newline="\n")
    subprocess.run([llvm("llvm-profdata"), "merge", source, "-o", merged], check=True, timeout=120)
    # A few functions differ by platform. `check` reports a profile that is stale.
    return [f"-Cprofile-use={merged}", "-Cllvm-args=-no-pgo-warn-mismatch"]


def as_text(files):
    command = [llvm("llvm-profdata"), "merge", "-text", "-sparse", *files]
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "profile.txt"
        subprocess.run([*command, "-o", out], check=True, timeout=300)
        if out.stat().st_size > MAX_PROFILE_BYTES:
            raise ValueError("merged text profile is too large")
        return out.read_text(encoding="utf-8")


def install(built, dest):
    # Replace, never write through: macOS caches a loaded library's signature.
    dest.parent.mkdir(parents=True, exist_ok=True)
    staged = dest.with_name(dest.name + ".new")
    shutil.copy2(built, staged)
    staged.replace(dest)


def build(src, env, work, triple=None):
    host = rust()[1]
    triple = triple or host
    flags = rustflags(src, triple, env, work)
    if not flags:
        print(f"No play profile for {triple}; building without PGO", file=sys.stderr)
    built = library(cargo(src, triple, env, flags, work / "build"), src)
    folder = "release" if triple == host else f"{triple}/release"
    dest = src / "target" / folder / built.name
    install(built, dest)
    print(dest)


def instrumented(src, triple, env, work):
    """Build a core that records its play. Its object file is kept for `check`."""
    flags = [f"-Cprofile-generate={work / 'raw'}", "--emit=obj"]
    return library(cargo(src, triple, env, flags, work / "record"), src)


def check(src, env, work, triple=None, required=True):
    """Report how much of the profile a target uses. Fail on a stale one if required.

    A target's own profile must always fit, since it was recorded there.
    """
    triple = triple or rust()[1]
    path = profile_path(src, triple)
    if not path.exists():
        print("no play profile recorded")
        return
    core = instrumented(src, triple, env, work)
    # Read the core before linking: Windows' linker leaves out most of these records.
    linked = core.parent / "deps" / (core.stem.removeprefix("lib") + ".o")
    text, named = stored(src, triple, env, work)
    kept = named * share(text, linked.read_bytes())
    notice = "::notice::" if env.get("GITHUB_ACTIONS") else ""
    print(f"{notice}play profile: {kept:.1%} of its work matches the source for {triple}", flush=True)
    own = path == src / own_profile(triple)
    if not (required or own):
        return
    if named < NAMED:
        raise ValueError(f"only {named:.0%} of the play profile's work is named in {triple}: "
                         + renew(src, triple))
    enough = CURRENT_OWN if own else CURRENT.get(triple.split("-")[0], CURRENT_ELSEWHERE)
    if kept < enough:
        raise ValueError(f"the play profile is out of date: {renew(src, triple)}")


def local_config(paths, core):
    """Lab's trusted local paths with `core` as the candidate."""
    paths = dict(paths, candidate=str(core))
    firmware = paths.pop("firmware", {})
    # JSON strings are also TOML strings.
    lines = ["[paths]", *(f"{key} = {json.dumps(value, ensure_ascii=False)}" for key, value in paths.items()),
             "[paths.firmware]", *(f"{json.dumps(key)} = {json.dumps(value, ensure_ascii=False)}"
                                   for key, value in firmware.items())]
    return "\n".join(lines) + "\n"


def record(src, env, work, local, cases):
    if (src / own_profile(rust()[1])).exists():
        raise ValueError(f"this computer uses {own_profile(rust()[1])}: remove it to record the shared profile here")
    paths = tomllib.loads((src / local).read_text(encoding="utf-8"))["paths"]
    core = instrumented(src, rust()[1], env, work)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        config = Path(tmp) / "local.toml"
        config.write_text(local_config(paths, core), encoding="utf-8")
        subprocess.run(["sh", "tools/lab.sh", "--local", config, "suite", "run", *cases], cwd=src,
                       check=True, env=dict(os.environ, LLVM_PROFILE_FILE=f"{tmp}/%4m.profraw"))
        raw = sorted(Path(tmp).glob("*.profraw"))
        if not raw:
            raise ValueError("Lab recorded nothing from the candidate")
        store(src / PROFILE, raw, rust()[1])


def store(path, raw, triple):
    text = neutral(as_text(raw), standard_crates(triple))
    path.write_bytes(gzip.compress(text.encode(), 9, mtime=0))
    print(f"{path.name}: {len(functions(text))} functions, {path.stat().st_size} bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    modes = parser.add_subparsers(dest="mode", required=True)
    for name, text in (("build", "build the core with its profile, into target/"),
                       ("check", "fail if the profile no longer matches the source")):
        mode = modes.add_parser(name, help=text)
        mode.add_argument("--target", help="Rust target triple; the default is this computer")
    record_args = modes.add_parser("record", help="replay trusted local suites and replace the profile",
                                   allow_abbrev=False)
    record_args.add_argument("--local", default="retroflux.local.toml")
    record_args.epilog = "Additional arguments go to Lab suite run (default: all acceptance cases)."
    mode = modes.add_parser("instrument", help="build a core that records its play, to run elsewhere")
    mode.add_argument("--target", required=True)
    mode = modes.add_parser("import", help="give one target its own profile, recorded elsewhere")
    mode.add_argument("--target", required=True)
    mode.add_argument("raw", nargs="+", type=Path, help=".profraw files")
    # `mise run pgo:record -- --suite NAME` reaches us without its `--`.
    args, extra = parser.parse_known_args()
    if extra and args.mode != "record":
        parser.error(f"unrecognized arguments: {' '.join(extra)}")
    if extra[:1] == ["--"]:
        extra = extra[1:]
    src = Path.cwd()
    work = src / "target/pgo"
    work.mkdir(parents=True, exist_ok=True)
    env = {key: value for key, value in os.environ.items()
           if key not in ("CARGO_BUILD_TARGET", "CARGO_TARGET_DIR")}
    try:
        if args.mode == "build":
            build(src, env, work, args.target)
        elif args.mode == "check":
            check(src, env, work, args.target)
        elif args.mode == "instrument":
            print(instrumented(src, args.target, env, work))
        elif args.mode == "import":
            if args.target == SHARED_ONLY:
                raise ValueError(f"{SHARED_ONLY} always uses the shared profile")
            store(src / own_profile(args.target), args.raw, args.target)
        else:
            jobs = min(32, max(1, (os.cpu_count() or 1) // 4))
            record(src, env, work, args.local, extra or ["--group", "acceptance", "--jobs", str(jobs)])
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"pgo: {error}\n")


if __name__ == "__main__":
    main()
