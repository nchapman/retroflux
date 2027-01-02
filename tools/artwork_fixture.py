"""Stage anonymous local box fronts for artwork_bench. Never modify the source."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import sqlite3


COUNT = 2000
# Pair by game before sampling, so both workloads use exactly the same titles.
PAIRS = """
SELECT s.path, s.bytes, l.path, l.bytes FROM image i
JOIN image_file s ON s.image_id=i.id AND s.size='small'
JOIN image_file l ON l.image_id=i.id AND l.size='large'
WHERE i.kind='box_front' AND i.ordinal=0
ORDER BY s.path, l.path
"""


def source(images, name, size):
    if not re.fullmatch(r"[a-f0-9]{2}/[a-f0-9]{32}\.webp", name):
        raise ValueError("unexpected image key")
    path = images / name
    if path.parent.is_symlink() or path.is_symlink() or not path.is_file():
        raise ValueError("expected regular local image")
    if not 0 < size <= 8 * 1024 * 1024 or path.stat().st_size != size:
        raise ValueError("invalid image size")
    return path


def stage(data, output, mixed):
    db = data / "release/retroflux.sqlite"
    images = data / "images"
    if images.is_symlink() or not images.is_dir():
        raise ValueError("expected local image directory")
    output.mkdir()  # Never overwrite an existing fixture or a real library.
    try:
        populate(db, images, output, mixed)
    except BaseException:
        shutil.rmtree(output)
        raise


def populate(db, images, output, mixed):
    if mixed:
        from PIL import Image

    media = output / "downloaded_media/gb/miximages"
    media.mkdir(parents=True)
    connection = sqlite3.connect(db.resolve().as_uri() + "?mode=ro", uri=True)
    seen = set()
    formats = ["png"] + ["jpg"] * 3 + ["webp"] * 6 if mixed else ["webp"]
    total = 0
    try:
        for small, small_size, large, large_size in connection.execute(PAIRS):
            i = len(seen)
            ext = formats[i % len(formats)]
            src = (
                source(images, large, large_size)
                if ext == "jpg"
                else source(images, small, small_size)
            )
            digest = hashlib.sha256(src.read_bytes()).digest()
            if digest in seen:
                continue
            seen.add(digest)
            dest = media / f"Game {i:04}.{ext}"
            if ext == "webp":
                shutil.copyfile(src, dest)
            else:
                with Image.open(src, formats=["WEBP"]) as image:
                    rgb = image.convert("RGB")
                    if ext == "jpg":
                        rgb.save(dest, quality=85)
                    else:
                        rgb.save(dest)
            total += dest.stat().st_size
            if len(seen) == COUNT:
                print(f"{COUNT} distinct sources; {total} bytes; "
                      + ("1200 WebP, 600 JPEG, 200 PNG" if mixed else "2000 WebP"))
                return
    finally:
        connection.close()
    raise ValueError(f"need {COUNT} distinct covers; found {len(seen)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path, help="trusted Retroflux DB data directory")
    parser.add_argument("output", type=Path, help="new private directory outside Git")
    parser.add_argument("--mixed", action="store_true", help="convert some WebPs with Pillow")
    args = parser.parse_args()
    stage(args.data, args.output, args.mixed)
