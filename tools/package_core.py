"""Package one reviewed Retroflux core locally, without loading it or publishing."""

import argparse
import hashlib
import re
import stat
import struct
import zipfile
from contextlib import ExitStack
from pathlib import Path


TARGETS = {
    "windows-x86_64": ".dll",
    "linux-x86_64": ".so",
    "linux-armv7": ".so",
    "macos-arm64": ".dylib",
    "android-arm64": "_android.so",
}
# Android devices may use 16 KB memory pages, where a library linked for 4 KB may
# not load. NDKs before r28 link for 4 KB unless told otherwise.
ANDROID_PAGE = 16384
ANDROID_RUSTFLAGS = f"-Clink-arg=-Wl,-z,max-page-size={ANDROID_PAGE}"
SAVESTATE_FEATURES = ("basic", "serialized", "deterministic")
NUMBER = r"(?:0|[1-9][0-9]*)"
NOTICE = re.compile(
    r"(?:[A-Za-z0-9][A-Za-z0-9._+-]*[-_])?(?:LICENSE|NOTICE|COPYING|COPYRIGHT)S?"
    r"(?:[-_][A-Za-z0-9_-]+)?(?:\.txt|\.md)?"
)


def regular(path):
    status = path.lstat()
    if not stat.S_ISREG(status.st_mode) or not status.st_size:
        raise ValueError(f"expected a nonempty regular file, not a link: {path.name}")


def text(path):
    regular(path)
    data = path.read_bytes()
    if not data.decode("utf-8").strip() or re.search(rb"[\x00-\x08\x0b\x0e-\x1f\x7f]", data):
        raise ValueError(f"expected plain UTF-8 text: {path.name}")
    return data


def metadata(path, core_id, version):
    data = text(path)
    # Lab's .info is line-oriented, not general TOML. In particular, no includes.
    fields = {}
    lines = data.decode().replace("\r\n", "\n").removesuffix("\n").split("\n")
    for line in lines:
        match = re.fullmatch(r'([a-z_]+) = (?:"([^"\\#]+)"|(0))', line)
        if not match or match[1] in fields:
            raise ValueError("malformed or duplicate .info field")
        if (match[1] == "firmware_count") != (match[3] == "0"):
            raise ValueError("expected quoted .info values except firmware_count = 0")
        fields[match[1]] = match[2] or match[3]
    required = {
        "display_name", "corename", "display_version", "categories", "systemname",
        "license", "supported_extensions", "needs_fullpath", "supports_no_game",
        "savestate", "firmware_count",
    }
    optional = {"manufacturer", "systemid", "authors", "database", "savestate_features"}
    if not required <= fields.keys() <= required | optional:
        raise ValueError("expected Lab .info fields including license and no firmware entries")
    if re.sub("[- ]", "_", fields["corename"].lower()) != core_id:
        raise ValueError(".info corename does not match the core ID")
    if fields["display_version"] != version:
        raise ValueError(".info display_version does not match --version")
    if (fields["categories"] != "Emulator"
            or not re.fullmatch(r"[A-Za-z0-9]+(?:\|[A-Za-z0-9]+)*", fields["supported_extensions"])
            or any(not value.isprintable() or value.strip() != value for value in fields.values())
            or any(fields[key] not in ("true", "false")
                   for key in ("needs_fullpath", "supports_no_game", "savestate"))):
        raise ValueError("invalid .info values")
    if fields["savestate"] == "true" and "savestate_features" not in fields:
        raise ValueError("missing .info savestate_features: regenerate with retroflux-lab core-info; "
                         "RetroArch assumes deterministic support when omitted")
    if "savestate_features" in fields and (
            fields["savestate"] != "true" or fields["savestate_features"] not in SAVESTATE_FEATURES):
        raise ValueError("invalid .info savestate_features")
    return data


class SmallAndroidPages(ValueError):
    """Only local development APKs may still include a legacy core."""


def load_alignments(data):
    """The alignment of each LOAD segment in a little-endian ELF64 library."""
    offset, = struct.unpack_from("<Q", data, 32)
    size, count = struct.unpack_from("<HH", data, 54)
    if offset < 64 or size != 56 or offset + size * count > len(data):
        return []
    headers = (struct.unpack_from("<II6Q", data, offset + size * i) for i in range(count))
    return [header[-1] for header in headers if header[0] == 1]  # PT_LOAD


def check_library(data, target):
    # Header sanity checks only; preflight and conformance remain separate gates.
    if target == "macos-arm64":
        valid = (len(data) >= 32 and data[:8] == bytes.fromhex("cffaedfe 0c000001")
                 and data[12:16] == bytes.fromhex("06000000"))  # MH_DYLIB
    elif target == "windows-x86_64":
        offset = int.from_bytes(data[60:64], "little")
        pe = data[offset:offset + 26]
        valid = (data.startswith(b"MZ") and pe.startswith(b"PE\0\0\x64\x86")
                 and pe[24:] == b"\x0b\x02" and pe[23] & 0x20)  # PE32+, DLL
    elif target == "linux-armv7":
        flags = int.from_bytes(data[36:40], "little")
        valid = (len(data) >= 52 and data.startswith(b"\x7fELF\x01\x01\x01")
                 and data[16:20] == bytes((3, 0, 40, 0))  # ELF32 ET_DYN, EM_ARM
                 and flags & 0xff000600 == 0x05000400)  # EABI5, hard-float only
    else:
        machine = 183 if target == "android-arm64" else 62
        valid = (len(data) >= 64 and data.startswith(b"\x7fELF\x02\x01\x01")
                 and data[16:20] == bytes((3, 0, machine, 0)))  # ELF64 ET_DYN
    if not valid:
        raise ValueError(f"expected a shared library header for {target}")
    if target == "android-arm64":
        try:
            alignments = load_alignments(data)
        except struct.error:
            alignments = []
        if not alignments or any(not a or a & (a - 1) for a in alignments):
            raise ValueError("expected valid Android LOAD segments for 16 KB pages")
        if min(alignments) < ANDROID_PAGE:
            raise SmallAndroidPages("expected an Android library linked for 16 KB pages; "
                                    f"build with RUSTFLAGS={ANDROID_RUSTFLAGS}")


def collect(args):
    match = re.fullmatch(r"([a-z][a-z0-9]*(?:_[a-z0-9]+)*)_libretro\.info", args.info.name)
    if not match or len(match[1]) > 64:
        raise ValueError("expected <core_id>_libretro.info")
    core_id = match[1]
    if not re.fullmatch(rf"{NUMBER}\.{NUMBER}\.{NUMBER}", args.version) or len(args.version) > 32:
        raise ValueError("expected --version X.Y.Z")
    stem = args.info.stem
    library_name = stem + TARGETS[args.target]
    allowed = {library_name}
    if args.target != "windows-x86_64":
        allowed.add(f"lib{stem}{Path(library_name).suffix}")
    if args.core.name not in allowed:
        raise ValueError(f"expected {library_name} or matching Cargo output")
    regular(args.core)
    library = args.core.read_bytes()
    check_library(library, args.target)
    if args.license.name not in ("LICENSE", "LICENSE.txt", "LICENSE.md", "COPYING"):
        raise ValueError("expected LICENSE, LICENSE.txt, LICENSE.md or COPYING")
    files = {
        library_name: library,
        args.info.name: metadata(args.info, core_id, args.version),
        "LICENSE": text(args.license),
    }
    if args.revision:
        if args.revision.name != "REVISION":
            raise ValueError("expected a REVISION file containing a Git commit")
        revision = text(args.revision)
        if not re.fullmatch(rb"[0-9a-f]{40}(?:\r?\n)?", revision):
            raise ValueError("expected a full Git commit in --revision")
        files["REVISION"] = revision

    directory = args.notices_dir
    status = directory.lstat()
    if (not stat.S_ISDIR(status.st_mode)
            or getattr(status, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
        raise ValueError("expected a real --notices-dir, not a link")
    extra = list(directory.iterdir())
    if not extra:
        raise ValueError("empty --notices-dir")
    seen = {name.lower() for name in files} | {"notices"}
    for prefix, paths in (("", args.notice), ("notices/", extra)):
        for path in paths:
            name = prefix + path.name
            if (not NOTICE.fullmatch(path.name)
                    or re.match(r"(CON|AUX|PRN|NUL|COM[0-9]|LPT[0-9])\.", path.name, re.I)
                    or name.lower() in seen):
                raise ValueError(f"invalid or duplicate notice name: {name}")
            seen.add(name.lower())
            files[name] = text(path)
    return f"{core_id.replace('_', '-')}-{args.version}", files


def sums(hashes):
    return "".join(f"{hashes[name]}  {name}\n" for name in sorted(hashes)).encode("ascii")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def package(args):
    product, files = collect(args)
    hashes = {}
    if args.source:
        if not re.fullmatch(re.escape(product) + r"-source(?:-[a-z0-9]+)*\.(?:tar\.gz|zip)", args.source.name):
            raise ValueError(f"expected a {product}-source archive")
        regular(args.source)
        hashes[args.source.name] = digest(args.source)
    files["SHA256SUMS"] = sums({name: hashlib.sha256(data).hexdigest() for name, data in files.items()})
    archive = args.output_dir / f"{product}-{args.target}.zip"
    with ExitStack() as rollback:
        try:
            args.output_dir.mkdir(parents=True, exist_ok=False)
        except FileExistsError as error:
            raise ValueError("--output-dir already exists; choose a new directory") from error
        rollback.callback(args.output_dir.rmdir)
        write_archive(archive, files, rollback)
        hashes[archive.name] = digest(archive)
        manifest = args.output_dir / "SHA256SUMS"
        with manifest.open("xb") as output:
            rollback.callback(manifest.unlink)
            output.write(sums(hashes))
        rollback.pop_all()
    print(archive.name)


def write_archive(archive, files, rollback):
    # Stored entries avoid compressor differences. ZipInfo defaults to 1980-01-01.
    with zipfile.ZipFile(archive, "x") as output:
        rollback.callback(archive.unlink)
        for name in sorted(files):
            entry = zipfile.ZipInfo(name)
            entry.create_system = 3
            entry.external_attr = (stat.S_IFREG | 0o644) << 16
            output.writestr(entry, files[name])
    with zipfile.ZipFile(archive) as check:
        if check.namelist() != sorted(files) or any(check.read(k) != v for k, v in files.items()):
            raise ValueError("archive verification failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--core", type=Path, required=True, help="trusted export or Cargo library")
    parser.add_argument("--info", type=Path, required=True, help="reviewed <id>_libretro.info")
    parser.add_argument("--version", required=True, help="product version X.Y.Z")
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--license", type=Path, required=True)
    parser.add_argument("--notice", type=Path, action="append", required=True, help="repeat for root notices")
    parser.add_argument("--notices-dir", type=Path, required=True, help="flat directory of reviewed notices")
    parser.add_argument("--revision", type=Path, help="file containing the full core commit")
    parser.add_argument("--source", type=Path, help="corresponding source archive to hash only")
    parser.add_argument("--output-dir", type=Path, required=True, help="new directory for ZIP and SHA256SUMS")
    try:
        package(parser.parse_args())
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
