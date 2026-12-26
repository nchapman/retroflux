"""Preserve port-specific notices outside Cargo's dependency license inventory."""

import shutil
import tomllib


def legacy_pico(version, license_name):
    # Rebuilding published tags must not relabel their original code.
    return version in ("0.1.0", "0.1.1") and license_name == "Unspecified (see notices)"


def required(root, product):
    """Root files required in both vendored source and binary distributions."""
    if product == "retroflux-genesis":
        return "LICENSE-Genesis-Plus-GX.txt", "NOTICE-Genesis-Plus-GX.md"
    if product == "retroflux-psx":
        return "COPYING", "NOTICE-Beetle"
    if product in ("retroflux-p8", "retroflux-pico"):
        manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
        meta = tomllib.loads((root / "libretro/core-info.toml").read_text(encoding="utf-8"))
        notices = ("NOTICE-FAKE-08", "NOTICE-Retroflux")
        try:
            package = manifest["workspace"]["package"]
            version = package["version"]
        except (KeyError, TypeError) as error:
            raise ValueError("missing P8 workspace package version") from error
        if (product == "retroflux-pico" and "license" not in package
                and legacy_pico(version, meta.get("license"))):
            return notices
        if package.get("license") != "MIT" or meta.get("license") != "MIT":
            raise ValueError("expected MIT for P8 workspace and core metadata")
        return ("LICENSE", *notices)
    return ("LICENSE",)


def header(path, marker, end="*/"):
    text = path.read_text(encoding="utf-8")
    return text[:text.index(end, text.index(marker)) + len(end)] + "\n"


def collect(root, product):
    # The binary packager includes root LICENSE/COPYING/NOTICE files and notices/.
    dest = root / "notices"
    if product == "retroflux-genesis":
        license_file = root / "LICENSE-Genesis-Plus-GX.txt"
        shutil.copyfile(license_file, root / "LICENSE")
        shutil.copyfile(root / "src/m68k/NOTICE", dest / "NOTICE-Musashi")
        z80 = header(root / "src/z80.rs", "Copyright Juergen Buchmueller")
        blip = header(root / "src/sound/blip.rs", "Library Copyright")
        (dest / "NOTICE-Z80").write_text(z80, encoding="utf-8")
        (dest / "NOTICE-Blip").write_text(
            blip + "\nThe full LGPL 2.1 text is in LICENSE-Genesis-Plus-GX.txt.\n", encoding="utf-8")
    elif product == "retroflux-gb":
        blipper = header(root / "src/apu/sinc.rs", "Copyright (C) 2013")
        (dest / "NOTICE-Gambatte").write_text(
            "libgambatte: Copyright (C) 2007–2010 Sindre Aamås (sinamas). GPL-2.0-only.\n"
            "See PLAN.md in the source distribution for provenance and attribution.\n\n" + blipper,
            encoding="utf-8")
    elif product == "retroflux-psx":
        shutil.copyfile(root / "COPYING", root / "LICENSE")
