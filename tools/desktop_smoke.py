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
        # Xvfb has no desktop services. The PPA build can abort on diagnostic
        # teardown with the optional desktop menu enabled.
        cfg += ('video_context_driver = "x"\nsuspend_screensaver_enable = "false"\n'
                'desktop_menu_enable = "false"\n')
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
         '[INFO] [Display]', '[INFO] [Audio]', '[INFO] [State]', '[INFO] [GL] Vendor:'))))


def control_finished(trace):
    events = [line for line in trace if line.startswith(('run frame=', 'shutdown '))
              or line in ('poll', 'unload', 'deinit')]
    return events == ['run frame=0', 'poll', 'run frame=1', 'poll', 'run frame=2', 'poll',
                      'shutdown accepted=true', 'unload', 'deinit']


def control(exe, diagnostic):
    # Unlike the release probes, observe-memory requests shutdown after frame 3.
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        for directory in ('save', 'states', 'system'):
            (home / directory).mkdir()
        trace = home / 'trace'
        cfg = home / 'retroarch.cfg'
        cfg.write_text(settings(home, False), encoding='utf-8')
        rom = home / 'control.diag'
        rom.write_bytes(b'test\0data')
        env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp, RETROFLUX_SCENARIO='observe-memory',
                   RETROFLUX_TRACE=str(trace))
        result = subprocess.run([exe, '--verbose', '--config', cfg, '-L', diagnostic,
                                 '--max-frames', '120', rom], cwd=home, env=env, timeout=60,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        events = trace.read_text().splitlines() if trace.is_file() else []
        state = any(f.stat().st_size for f in (home / 'states').rglob('*.auto'))
        log = result.stdout.decode(errors='replace')
        if result.returncode or not state or not control_finished(events) or '[ERROR]' in log:
            print(log[-5000:])
            print(f'FAIL independent control exit={result.returncode}, state={state}, '
                  f'last events={events[-6:]}', flush=True)
            return False
        print('PASS independent control: three frames, shutdown, state and teardown', flush=True)
        return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('desktop', type=Path)
    parser.add_argument('probes', type=Path)
    parser.add_argument('retroarch', type=Path)
    parser.add_argument('--control', type=Path, help='independent Linux diagnostic library')
    args = parser.parse_args()
    desktop = args.desktop.resolve(strict=True)
    cli = desktop / ('retroflux.exe' if WINDOWS else 'retroflux')
    retroarch = args.retroarch.resolve()
    failed = False
    if args.control is not None:
        try:
            failed = not control(retroarch, args.control.resolve(strict=True))
        except (ValueError, subprocess.TimeoutExpired, OSError) as error:
            if isinstance(error, subprocess.TimeoutExpired) and error.stdout:
                print(error.stdout[-5000:].decode(errors='replace'))
            print('FAIL independent control', error, flush=True)
            failed = True
    for port in ('gb', 'gba', 'nes', 'snes'):
        core = desktop / (f'retroflux_{port}_libretro' + ('.dll' if WINDOWS else '.so'))
        rom = (args.probes / probe_name(port)).resolve(strict=True)
        for exe, reference in ((cli, False), (retroarch, True)):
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
