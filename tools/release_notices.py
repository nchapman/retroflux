"""Preserve port-specific notices outside Cargo's dependency license inventory."""

import hashlib
import shutil
import tomllib


# Preserve the port's file-specific credits alongside the root licenses.
PROVENANCE = {
    "retroflux-dc": ("PLAN.md", "docs/aica.md", "docs/arm7.md", "docs/board-probe.md", "docs/gdrom.md",
                     "docs/maple.md", "docs/pvr.md", "docs/recompiler.md", "docs/reios.md", "docs/sh4-probe.md",
                     "docs/sh4-timing.md"),
    "retroflux-ng": ("docs/reference.md", "docs/cpu-traces.md"),
}
FBNEO_SHA256 = "96fca694dfe45cd8cc5cb68ab2c6e10efa1ec3d6d1660205a8be30d5dbce81ab"
NG_TERMS = ("**Non-commercial use only.** No sale, lease, rental, monetary profit or donation requests. "
            "Make source changes public. Redistribute with complete corresponding source including "
            "components (subject to the system exception), all notices and the verbatim licenses. "
            "See LICENSE-FBNeo and LICENSE-Genesis-Plus-GX.txt.")


def legacy_pico(version, license_name):
    # Rebuilding published tags must not relabel their original code.
    return version in ("0.1.0", "0.1.1") and license_name == "Unspecified (see notices)"


def required(root, product):
    """Source inputs required for the product's notices."""
    if product == "retroflux-dc":
        manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
        workspace = manifest.get("workspace")
        package = workspace.get("package") if isinstance(workspace, dict) else None
        if not isinstance(package, dict) or package.get("license") != "GPL-2.0-only":
            raise ValueError("expected GPL-2.0-only for DC workspace")
        return "LICENSE", "NOTICE-Retroflux", *PROVENANCE[product]
    if product == "retroflux-ng":
        return ("LICENSE-FBNeo", "LICENSE-Genesis-Plus-GX.txt", "NOTICE-Genesis-source.md",
                "NOTICE-Retroflux", "src/m68k/NOTICE", *PROVENANCE[product])
    if product in ("retroflux-md", "retroflux-genesis"):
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
    if product == "retroflux-ng":
        # Mixed encoding: preserve the exact upstream bytes pinned by tools/build-reference.sh.
        digest = hashlib.sha256((root / "LICENSE-FBNeo").read_bytes()).hexdigest()
        if digest != FBNEO_SHA256:
            raise ValueError("unreviewed LICENSE-FBNeo")
        z80 = header(root / "src/z80.rs", "Copyright Juergen Buchmueller")
        (dest / "NOTICE-Z80").write_text(z80, encoding="utf-8")
        credits = []
        for module in ("ym", "ym/adpcm", "ym/psg", "ym/fm", "ym/fm/operator"):
            path = root / f"src/mvs/{module}.rs"
            credits.append(header(path, "Copyright (C)", "\n\n"))
        (dest / "NOTICE-YM2610").write_text("".join(credits), encoding="utf-8")
    elif product in ("retroflux-md", "retroflux-genesis"):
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
