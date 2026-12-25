"""Build a reviewed desktop bundle offline from six pinned vendored source releases."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import re
import shutil
import tarfile
import tempfile
import tomllib

from package_core import NUMBER, TARGETS, digest, regular, sums
import release_build as release


PRODUCTS = ("retroflux", "retroflux-gb", "retroflux-gba", "retroflux-nes", "retroflux-snes", "retroflux-psx")


def prepare(pins, sources, work):
    if pins.keys() != set(PRODUCTS):
        raise ValueError("expected pins for exactly " + ", ".join(PRODUCTS))
    roots = {}
    for product in PRODUCTS:
        pin = pins[product]
        if (pin.keys() != {"version", "revision", "sha256"}
                or not re.fullmatch(rf"{NUMBER}\.{NUMBER}\.{NUMBER}", pin["version"])
                or not re.fullmatch("[0-9a-f]{40}", pin["revision"])
                or not re.fullmatch("[0-9a-f]{64}", pin["sha256"])):
            raise ValueError(f"invalid pin for {product}")
        name = f"{product}-{pin['version']}"
        archive = work / f"{name}-source-vendored.tar.gz"
        regular(sources / archive.name)
        shutil.copyfile(sources / archive.name, archive)
        if digest(archive) != pin["sha256"]:
            raise ValueError(f"source checksum mismatch for {product}")
        with tarfile.open(archive, "r:gz") as tar:
            for member in tar:
                path = Path(member.name)
                if not member.isfile() or ".." in path.parts or not path.is_relative_to(name):
                    raise ValueError(f"unexpected source entry in {archive.name}")
                tar.extract(member, work, filter="data")
        src = work / name
        release.validate_source(src, work, product, pin["version"])
        if (src / "REVISION").read_text(encoding="ascii").strip() != pin["revision"]:
            raise ValueError(f"wrong source revision for {product}")
        roots[product] = src, archive
    return roots


def bundle(pins, sources, output, work, *, license_review_approved=False):
    if not license_review_approved:
        raise ValueError("bundle distribution requires explicit license review approval")
    # Check the entire input set before executing any build scripts or binaries.
    roots = prepare(pins, sources, work)
    files = {}
    target = None
    for product, (src, source) in roots.items():
        build = work / product
        build.mkdir()
        version = pins[product]["version"]
        ((host, payload),) = release.build_files(src, output, product, version, None, build)
        if target and target != host:
            raise ValueError("mixed desktop targets")
        target = host
        files[f"Sources/{source.name}"] = source
        stem = product.replace("-", "_") + "_libretro"
        for name, data in payload.items():
            if name == "INSTALL.md":
                continue
            if name.startswith("Cores/") or name in ("retroflux", "retroflux.exe", "retroflux-lab", "retroflux-lab.exe"):
                dest = name
            elif name in (stem + TARGETS[host], stem + ".info"):
                dest = f"Cores/{name}"
            else:
                dest = f"notices/{product}/{name}"
            if dest in files:
                raise ValueError(f"duplicate bundle file: {dest}")
            files[dest] = data

    files["INSTALL.md"] = f"""# Retroflux desktop bundle

Extract to a fresh directory. Keep Cores/ beside Retroflux and Lab.
{release.launcher_instructions(target)}Pulse runs without content. For GB, GBA, NES, SNES and PSX use your own game files.
PSX requires your own US BIOS scph5501.bin (512 KiB) in ROOT/BIOS/.
Load only trusted libraries. No games or BIOS are included.

See BUILD.json for versions and revisions, notices/ for each product's terms,
and Sources/ for complete corresponding sources including REBUILD.txt.
Keep these with the binaries. Verify extracted files against SHA256SUMS.
""".encode()
    record = {"target": target, "products": pins}
    files["BUILD.json"] = (json.dumps(record, indent=2, sort_keys=True) + "\n").encode()
    files["SHA256SUMS"] = sums({name: hashlib.sha256(data).hexdigest() if isinstance(data, bytes) else digest(data)
                                for name, data in files.items()})
    path = output / f"retroflux-{pins['retroflux']['version']}-bundle-{target}.zip"
    with ExitStack() as rollback:
        release.write_zip(path, files, rollback)
        checksum = path.with_suffix(".zip.sha256")
        with checksum.open("xb") as stream:
            rollback.callback(checksum.unlink)
            stream.write(sums({path.name: digest(path)}))
        rollback.pop_all()
    return path


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--pins", required=True, type=Path, help="trusted product pins (TOML)")
    parser.add_argument("--sources", required=True, type=Path, help="local vendored release tarballs")
    parser.add_argument("--output", required=True, type=Path, help="existing output directory")
    parser.add_argument("--license-review-approved", action="store_true", required=True,
                        help="confirm review and approval of the exact combined distribution")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        print(bundle(tomllib.loads(args.pins.read_text(encoding="utf-8")), args.sources,
                     args.output.resolve(), Path(tmp).resolve(), license_review_approved=args.license_review_approved))
