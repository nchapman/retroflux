"""Run reviewed batches of standalone Lab model playtests, never acceptance."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import threading

import playtest_openrouter as router
from playtest_controls import SYSTEMS, controls, goal, validate_guide
from playtest_research import get_guide, write_json
from playtest_sheet import make_sheet


def checksum(path):
    with path.open('rb') as src:
        return hashlib.file_digest(src, 'sha256').hexdigest()


def snapshot_firmware(mappings, directory):
    # Match Lab firmware.rs and SDK valid_firmware_name before any paid research.
    # All games and review workers must see the very bytes we pin, even on long runs.
    remaining = 64 * 1024 * 1024
    seen = set()
    files = []
    for mapping in mappings:
        name, _, source = mapping.partition('=')
        if (not source or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,254}', name)
                or name.endswith('.') or name.lower() in seen
                or re.fullmatch(r'CON|PRN|AUX|NUL|(?:COM|LPT)[1-9]', name.split('.')[0].upper())):
            raise ValueError('expected --firmware NAME=FILE with distinct simple ASCII filenames')
        seen.add(name.lower())
        path = Path(source)
        if not path.is_file() or not 0 < (size := path.stat().st_size) <= remaining:
            raise ValueError(f'{name}: expected nonempty firmware file (64 MiB total limit)')
        with path.open('rb') as src:
            data = src.read(size + 1)
        if len(data) != size:
            raise ValueError(f'{name}: firmware size changed while reading')
        remaining -= size
        snapshot = directory / name
        snapshot.write_bytes(data)
        files.append(snapshot)
    return files


def cases(path):
    return validate_cases(json.loads(path.read_text()), path.parent)


def validate_cases(rows, root):
    if not isinstance(rows, list) or not rows:
        raise ValueError('expected a nonempty list of games')
    seen = set()
    for row in rows:
        name = row['id']
        if not re.fullmatch('[a-z0-9][a-z0-9_-]{0,79}', name) or name in seen:
            raise ValueError('invalid or duplicate case ID')
        seen.add(name)
        title = row['game']
        if not title.strip() or len(title) > 200 or not title.isprintable() or set('/\\') & set(title):
            raise ValueError(f'{name}: expected a public game title, not a file path')
        for field in ('content', 'guide'):
            if field in row or field == 'content':
                file = (root / row[field]).resolve(strict=True)
                if not file.is_file():
                    raise ValueError(f'{name}: expected a file for {field}')
                row[field] = file
    return rows


def play_command(args, case, directory, guide, env_file=None):
    objective = goal(guide, args.system)
    if args.planner_every:
        # A nearby guide objective is a waypoint, not a reason to end a regression route.
        field = 'evidence_frame' if args.planner_rewind else 'achieved_frame'
        objective = (f'Sustain active play through frame {args.decisions * args.hold}. '
                     f'Until then report {field}=0, even after reaching gameplay or a waypoint. '
                     'Keep progressing, change tactics when stuck, resume if paused and retry after loss. '
                     + objective)
    cmd = [args.lab, 'playtest', '--core', args.core, '--player', 'model',
           '--env-file', env_file or args.env_file, '--record-input', directory / 'route.rfr',
           '--decisions', str(args.decisions), '--hold', str(args.hold),
           '--goal', objective]
    if args.planner_every:
        cmd.extend(['--planner-every', str(args.planner_every)])
    if args.planner_rewind:
        cmd.append('--planner-rewind')
    if args.mode == 'live':
        cmd.extend(['--live', '--divergent-input', directory / 'divergent.rfr'])
    else:
        cmd.extend(['--preview', args.mode, '--preview-grid'])
    for choice in controls(guide, args.system):
        cmd.extend(['--choice', choice])
    for file in args.firmware_files:
        cmd.extend(['--firmware', f'{file.name}={file}'])
    if args.system == 'psx' and not args.controller:
        cmd.append('--single-pad')
    for option in args.option:
        cmd.extend(['--set-option', option])
    for controller in args.controller:
        cmd.extend(['--reference-controller', controller, '--candidate-controller', controller])
    return cmd + ['--', case['content']]


def guide_for(args, case, directory):
    saved = directory / 'guide.json'
    existing = saved.exists()
    if existing:
        entry = json.loads(saved.read_text())
    elif 'guide' in case:
        entry = {'guide': json.loads(case['guide'].read_text()), 'override': True}
    else:
        entry, cached = get_guide(args.cache, case['game'], args.system, args.research, args.key,
                                  model=router.FLASH if args.openrouter else None)
        entry = dict(entry, cached=cached)
    guide = validate_guide(entry['guide'])
    if (guide['game'], guide['system']) != (case['game'], args.system):
        raise ValueError('guide identifiers do not match the campaign case')
    if not existing:
        write_json(saved, entry)
    return entry


def capture(args, case, directory, entry, result):
    result['research_cost'] = 0 if entry.get('cached') else entry.get('cost', 0)
    route = directory / 'route.rfr'
    divergent = directory / 'divergent.rfr'
    receipt = directory / 'capture.json'
    if not receipt.exists():
        if route.exists() or divergent.exists():
            raise ValueError('recording without a capture receipt; inspect and use a new output directory')
        if args.env_file and checksum(args.env_file) != args.env_digest:
            args.stop.set()
            raise ValueError('decision configuration changed during campaign')
        endpoint = (router.bridge(args.key, directory, args.planner_every, gemini_recovery=args.gemini_recovery)
                    if args.openrouter else nullcontext(args.env_file))
        with endpoint as env_file, (directory / 'play.log').open('ab') as log, subprocess.Popen(
                play_command(args, case, directory, entry['guide'], env_file),
                stdout=log, stderr=subprocess.STDOUT, start_new_session=True) as child:
            try:
                code = child.wait(timeout=3600)
            except (subprocess.TimeoutExpired, KeyboardInterrupt):
                # Lab may have children blocked inside native cores. Kill the
                # isolated group before Popen's context manager reaps Lab.
                args.stop.set()
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                raise
        expected = divergent if code else route
        if not expected.is_file():
            # Stop issuing work on model, configuration or verification failures.
            args.stop.set()
            raise ValueError('Lab playtest failed; see private play.log')
        write_json(receipt, {'file': expected.name, 'sha256': checksum(expected)})
    if route.exists() == divergent.exists():
        raise ValueError('expected exactly one recording')
    recording = route if route.exists() else divergent
    check_receipt(directory, recording)
    info = json.loads(subprocess.check_output(
        [args.lab, 'recording', 'info', recording, '--json'], stderr=subprocess.DEVNULL, timeout=30))
    if not info['verified']:
        raise ValueError('recording integrity check failed')
    result.update(recording=recording.name, frames=info['frames'], checksum=info['checksum'],
                  replay='matched' if recording == route else 'divergent')
    make_sheet(args.lab, args.core, case['content'], recording, args.option,
               args.controller, directory / 'review.png', firmware=args.firmware_files)
    result['status'] = 'review'


def check_receipt(directory, recording):
    saved = json.loads((directory / 'capture.json').read_text())
    if saved != {'file': recording.name, 'sha256': checksum(recording)}:
        raise ValueError('recording no longer matches its capture receipt')


def run_case(args, case):
    name = case['id']
    directory = args.output / 'cases' / name
    status = directory / 'result.json'
    # A failed worker stops new spending, not validation of earlier captures.
    if args.stop.is_set() and not status.exists():
        return None
    directory.mkdir(parents=True, exist_ok=True)
    content_hash = checksum(case['content'])
    pin = directory / 'content.sha256'
    if pin.exists() and pin.read_text() != content_hash:
        raise ValueError(f'{name}: input changed; use a new output directory')
    if not pin.exists():
        pin.write_text(content_hash)
    if status.exists():
        previous = json.loads(status.read_text())
        if previous['status'] == 'review':
            if not (directory / previous['recording']).is_file() or not (directory / 'review.png').is_file():
                raise ValueError(f'{name}: completed files missing')
            check_receipt(directory, directory / previous['recording'])
            return previous
        if not args.retry_failed or args.stop.is_set():
            return previous
    result = {'id': name, 'status': 'failed'}
    try:
        entry = guide_for(args, case, directory)
        # Another worker may have stopped the campaign during paid research.
        # Keep the guide, but leave the unplayed case pending for resume.
        if args.stop.is_set():
            return None
        capture(args, case, directory, entry, result)
    except (OSError, ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as error:
        result['error'] = str(error) if isinstance(error, ValueError) else type(error).__name__
    write_json(status, result)
    print(name, result['status'], result.get('replay', ''), result.get('frames', ''),
          result.get('error', ''), flush=True)
    return result


def approve(args, pilot):
    if pilot.get('replay') != 'matched' or pilot['status'] != 'review':
        raise ValueError('pilot must pass replay and contact sheet generation before batching')
    path = args.output / 'pilot.json'
    if path.exists():
        if json.loads(path.read_text())['checksum'] != pilot['checksum']:
            raise ValueError('pilot changed; review in a new output directory')
        return True
    if not args.approve_pilot:
        print('Watch the pilot and review its sheet. Resume with --approve-pilot FRAME EVENT.')
        return False
    frame, label = args.approve_pilot
    if not 1 <= int(frame) <= pilot['frames'] or not label.strip():
        raise ValueError('expected a visible gameplay event and a frame inside the pilot')
    write_json(path, dict(id=pilot['id'], checksum=pilot['checksum'], frame=int(frame), event=label))
    return True


def run(args):
    with tempfile.TemporaryDirectory() as work:
        args.firmware_files = snapshot_firmware(args.firmware, Path(work))
        return run_campaign(args)


def run_campaign(args):
    if args.gemini_recovery and not args.openrouter:
        raise ValueError('--gemini-recovery requires --openrouter')
    if (args.gemini_recovery or args.planner_rewind) and not args.planner_every:
        raise ValueError('recovery and rewind require --planner-every')
    if args.planner_rewind and args.mode == 'live':
        raise ValueError('--planner-rewind requires previews (--mode auto or replay)')
    rows = cases(args.manifest)
    if checksum(args.core) != args.core_sha256:
        raise ValueError('trusted core SHA-256 mismatch')
    args.key = os.environ.pop('OPENROUTER_API_KEY', None)
    args.stop = threading.Event()
    if args.openrouter:
        router.preflight(args.key)
    args.env_digest = checksum(args.env_file) if args.env_file else None
    config = dict(system=args.system, mode=args.mode, options=args.option,
                  decision_env=args.env_digest,
                  controllers=args.controller, decisions=args.decisions, hold=args.hold,
                  core=args.core_sha256, lab=checksum(args.lab), manifest=checksum(args.manifest),
                  overrides={r['id']: checksum(r['guide']) for r in rows if 'guide' in r})
    if args.firmware_files:
        config['firmware'] = {file.name: checksum(file) for file in args.firmware_files}
    if args.system == 'psx' and not args.controller:
        config['single_pad'] = True
    if args.planner_every:
        config.update(planner_every=args.planner_every, planner_goal='sustained-v1')
    if args.openrouter:
        config['openrouter'] = dict(player=router.PLAYER, flash=router.FLASH,
                                    adapter_sha256=checksum(Path(router.__file__)))
    if args.planner_rewind:
        config['planner_rewind'] = True
    if args.gemini_recovery:
        config['openrouter'].update(recovery=router.RECOVERY, recovery_limit=router.RECOVERY_LIMIT)
    pin = args.output / 'campaign.json'
    if pin.exists():
        if json.loads(pin.read_text()) != config:
            raise ValueError('campaign configuration changed; use a new output directory')
    else:
        write_json(pin, config)
    if args.approve_pilot and not (args.output / 'cases' / rows[0]['id'] / 'result.json').exists():
        raise ValueError('record and review the pilot first')
    if args.approve_pilot:
        prior = json.loads((args.output / 'cases' / rows[0]['id'] / 'result.json').read_text())
        if prior.get('status') != 'review':
            raise ValueError('finish and review the pilot before approval')
    pilot = run_case(args, rows[0])
    if not approve(args, pilot):
        return 0
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = [pilot, *pool.map(lambda row: run_case(args, row), rows[1:])]
    done = [r for r in results if r]
    write_json(args.output / 'results.json', done)
    matched = sum(r.get('replay') == 'matched' and r['status'] == 'review' for r in done)
    print(f'{matched}/{len(rows)} replay matches with sheets; {len(rows)-len(done)} pending')
    return int(matched != len(rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--system', choices=SYSTEMS, required=True)
    parser.add_argument('--lab', type=Path, default=Path('target/release/retroflux-lab'))
    parser.add_argument('--core', type=Path, required=True)
    parser.add_argument('--core-sha256', required=True)
    endpoint = parser.add_mutually_exclusive_group(required=True)
    endpoint.add_argument('--env-file', type=Path, help='trusted decision service file')
    endpoint.add_argument('--openrouter', action='store_true',
                          help='authorize paid Jev moves and optional Flash coaching with screenshots')
    parser.add_argument('--planner-every', type=int, choices=range(1, 9),
                        help='coach sustained gameplay after this many turns')
    parser.add_argument('--gemini-recovery', action='store_true',
                        help='authorize paid Gemini Decision 2 moves with screenshots on stalls, losses or rewinds')
    parser.add_argument('--planner-rewind', action='store_true',
                        help='let the planner rewind in preview mode; discarded moves still count')
    parser.add_argument('--output', type=Path, required=True, help='private campaign directory')
    parser.add_argument('--cache', type=Path, default=Path('.retroflux/guides'))
    parser.add_argument('--mode', choices=['live', 'auto', 'replay'], default='live')
    parser.add_argument('--firmware', action='append', default=[], metavar='NAME=FILE',
                        help='map a system filename to a trusted local file (repeatable; pinned by SHA-256)')
    parser.add_argument('--option', action='append', default=[])
    parser.add_argument('--controller', action='append', default=[])
    parser.add_argument('--jobs', type=int, choices=range(1, 33), default=1, metavar='N',
                        help='concurrent games after pilot approval (1–32, default 1)')
    parser.add_argument('--decisions', type=int, default=96)
    parser.add_argument('--hold', type=int, default=30)
    parser.add_argument('--research', action='store_true', help='allow paid OpenRouter guide requests')
    parser.add_argument('--approve-pilot', nargs=2, metavar=('FRAME', 'EVENT'))
    parser.add_argument('--retry-failed', action='store_true', help='retry failed steps, never replace a recording')
    args = parser.parse_args()
    if not 1 <= args.decisions <= 256 or not 3 <= args.hold <= 60:
        parser.error('expected 1–256 decisions and 3–60 frames per move')
    os.umask(0o077)
    try:
        args.output.mkdir(parents=True, exist_ok=True)
        with (args.output / '.lock').open('a') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return run(args)
    except (ValueError, TypeError, KeyError, OSError) as error:
        print(f'campaign: {error}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
