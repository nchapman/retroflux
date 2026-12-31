"""Stage the local Pulse export beside release-mode development hosts."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def stage(library):
    cores = library.parent / 'Cores'
    cores.mkdir(exist_ok=True)
    if cores.is_symlink():
        raise ValueError('development Cores directory must not be a link')
    # Cargo prefixes Unix cdylibs with lib; released core IDs do not.
    target = cores / library.name.removeprefix('lib')
    with tempfile.TemporaryDirectory(dir=cores) as tmp:
        staged = Path(tmp) / target.name
        shutil.copy2(library, staged)
        staged.replace(target)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument("--gles", action="store_true", help="Enable shared GLES for SDL2 handhelds")
    args = parser.parse_args()
    output = subprocess.check_output([
        sys.executable, '-B', Path(__file__).with_name('sdk_cargo.py'), 'build', '--locked', '--release',
        '-p', 'retroflux-pulse-libretro',
        '--message-format=json-render-diagnostics',
        *(['--features', 'gles'] if args.gles else []),
    ])
    library, = (Path(name) for msg in map(json.loads, output.splitlines())
                if msg['reason'] == 'compiler-artifact' and msg['target']['name'] == 'retroflux_pulse_libretro'
                for name in msg['filenames'] if Path(name).suffix in ('.dll', '.so', '.dylib'))
    stage(library)
