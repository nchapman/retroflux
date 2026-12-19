"""Run staged Windows or Linux builds with trusted, original probe cartridges."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from build_binaries import probe_name


CONFIG = Path(__file__).resolve().parents[1] / "tests/compatibility/retroarch.cfg"
WINDOWS = sys.platform == "win32"


def settings(home, load):
    folder = home.as_posix()
    if any(c in folder for c in '"\r\n#'):
        raise ValueError("unsupported RetroArch temporary directory")
    video = "gdi" if WINDOWS else "gl"
    cfg = (CONFIG.read_text().replace('@SAVE@', 'false' if load else 'true')
           .replace('video_driver = "null"', f'video_driver = "{video}"')
           .replace('menu_driver = "null"', 'menu_driver = "rgui"'))
    if load:
        cfg = cfg.replace('savestate_auto_load = "false"', 'savestate_auto_load = "true"')
    cfg += '\nmidi_driver = "null"\n'
    if not WINDOWS:
        cfg += 'video_context_driver = "x"\n'
        cfg = (cfg.replace('input_driver = "null"', 'input_driver = "x"')
               .replace('audio_driver = "null"', 'audio_driver = "pulse"')
               .replace('audio_enable = "false"', 'audio_enable = "true"'))
    cfg += '\npause_nonactive = "false"\naudio_mute_enable = "true"\n'
    return cfg.replace('@HOME@', folder)


def validate(log, reference, load, *, audio_disabled=False):
    if not reference:
        marker = 'Loaded state 0:' if load else 'Saved state 0:'
        return (any(line.startswith(marker) for line in log.splitlines())
                and 'Frames: 120' in log.splitlines())
    # RetroArch 1.22.2 on Windows logs this even with audio explicitly off.
    if audio_disabled:
        log = '\n'.join(line for line in log.splitlines()
                        if line != '[ERROR] failed_to_start_audio_driver')
    # Auto-load is asynchronous: its queued message alone isn't sufficient.
    marker = 'Auto-loading save state from' if load else 'Auto save state to'
    return (not any(bad in log for bad in ('[ERROR]', '[Environ] SHUTDOWN'))
            and not any('state' in line.lower() and 'failed' in line.lower()
                        for line in log.splitlines())
            and any(marker in line and 'succeeded' in line for line in log.splitlines())
            and (not load or 'Loading state' in log))


def play(home, exe, core, rom, reference, load):
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home))
    report = home / ('load.log' if load else 'save.log')
    audio_disabled = False
    if reference:
        cfg = home / 'retroarch.cfg'
        config = settings(home, load)
        audio_disabled = WINDOWS and 'audio_enable = "false"' in config.splitlines()
        cfg.write_text(config, encoding='utf-8')
        args = [exe, '--verbose', '--log-file', report, '--config', cfg, '-L', core,
                '--max-frames', '120', rom]
    else:
        args = [exe, 'run', '--core', core, '--frames', '120', '--system-dir', 'system',
                '--save-dir', 'save', '--no-gamepads', '--volume', '0', '--compatibility-report',
                '--load-state' if load else '--save-state', '0', rom]
    result = subprocess.run(args, cwd=home, env=env, capture_output=True, timeout=60)
    log = (result.stdout + result.stderr).decode(errors='replace')
    if report.is_file():
        log += '\n' + report.read_text(errors='replace')
    state = not reference or any(f.stat().st_size for f in (home / 'states').rglob('*.auto'))
    if result.returncode or not state or not validate(log, reference, load,
                                                      audio_disabled=audio_disabled):
        print(log[-5000:])
        raise ValueError(f'exit={result.returncode}, state={state}, log check failed')
    print('\n'.join(line for line in log.splitlines() if line.startswith(
        ('Audio queue:', 'Output:', 'warning: audio', '[WARN]', '[ERROR]',
         '[INFO] [Display]', '[INFO] [Audio]', '[INFO] [State]'))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('desktop', type=Path)
    parser.add_argument('probes', type=Path)
    parser.add_argument('retroarch', type=Path)
    args = parser.parse_args()
    desktop = args.desktop.resolve(strict=True)
    cli = desktop / ('retroflux.exe' if WINDOWS else 'retroflux')
    failed = False
    for port in ('gb', 'gba', 'nes', 'snes'):
        core = desktop / (f'retroflux_{port}_libretro' + ('.dll' if WINDOWS else '.so'))
        rom = (args.probes / probe_name(port)).resolve(strict=True)
        for exe, reference in ((cli, False), (args.retroarch.resolve(strict=True), True)):
            with tempfile.TemporaryDirectory() as tmp:
                home = Path(tmp)
                for directory in ('save', 'states', 'system'):
                    (home / directory).mkdir()
                for load in (False, True):
                    label = f"{port} {exe.name} {'load' if load else 'save'}"
                    try:
                        play(home, exe, core, rom, reference, load)
                    except (ValueError, subprocess.TimeoutExpired, OSError) as error:
                        print('FAIL', label, error, flush=True)
                        failed = True
                        break
                    print('PASS', label, flush=True)
    return int(failed)


if __name__ == '__main__':
    sys.exit(main())
