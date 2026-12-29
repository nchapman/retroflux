"""Check the actual ARM64 libraries staged for an Android development APK."""

import argparse
from pathlib import Path
import sys

from package_core import SmallAndroidPages, check_library


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-16k", action="store_true",
                        help="reject rather than warn about legacy LOAD alignment")
    parser.add_argument("libraries", type=Path, nargs="+")
    args = parser.parse_args()
    for library in args.libraries:
        try:
            check_library(library.read_bytes(), "android-arm64")
        except SmallAndroidPages as error:
            if args.require_16k:
                parser.error(f"{library.name}: {error}")
            print(f"warning: {library.name} may not load on devices with 16 KB pages", file=sys.stderr)
        except (OSError, ValueError) as error:
            parser.error(f"{library.name}: {error}")


if __name__ == "__main__":
    main()
