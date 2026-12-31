"""Offline checks for the v0.1.0 candidate builder."""

import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import build_binaries as builder
import desktop_smoke


class CandidateTests(unittest.TestCase):
    def test_mismatched_archive_is_rejected_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "retroflux-0.1.0-source.tar.gz"
            archive.write_bytes(b"not an approved source archive")
            with self.assertRaisesRegex(ValueError, "source checksum mismatch: retroflux-"):
                builder.unpack(root, root)
            self.assertEqual(list(root.iterdir()), [archive])

    def test_historical_frontend_retains_flat_pulse_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            host = "x86_64-unknown-linux-gnu"
            release = root / "target" / host / "release"
            release.mkdir(parents=True)
            for app in ("retroflux", "retroflux-lab"):
                (release / app).write_bytes(b"app")
            elf = bytearray(64)
            elf[:7] = b"\x7fELF\x02\x01\x01"
            elf[16:20] = bytes([3, 0, 62, 0])
            (release / "libretroflux_pulse_libretro.so").write_bytes(elf)
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "Frames: 60", "")) as run:
                builder.frontend(root, root, host, {}, root)
            self.assertNotIn("--features", run.call_args_list[0].args[0])
            self.assertEqual((root / "retroflux_pulse_libretro.so").read_bytes(), elf)

    def test_stage_pulse_uses_pinned_sdk_and_player_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(__file__).with_name("stage_pulse.py")
            library = Path(tmp) / "libretroflux_pulse_libretro.so"
            library.write_bytes(b"pulse")
            artifact = {"reason": "compiler-artifact", "target": {"name": "retroflux_pulse_libretro"},
                        "filenames": [str(library)]}
            with patch.object(sys, "argv", [str(script), "--gles"]), \
                    patch.object(subprocess, "check_output", return_value=json.dumps(artifact).encode()) as build:
                runpy.run_path(str(script), run_name="__main__")
            command = build.call_args.args[0]
            self.assertEqual(command[2], script.with_name("sdk_cargo.py"))
            self.assertIn("--locked", command)
            self.assertEqual(command[-2:], ["--features", "gles"])
            self.assertEqual((library.parent / "Cores/retroflux_pulse_libretro.so").read_bytes(), b"pulse")

    def test_stalled_tool_has_a_deadline(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(subprocess.TimeoutExpired):
                builder.run(sys.executable, "-c", "import threading; threading.Event().wait(5)",
                            cwd=tmp, timeout=0.1)

    def test_snes_probe_has_the_cartridge_extension_used_by_both_frontends(self):
        self.assertEqual(builder.probe_name("snes"), "conformance.sfc")
        for port in ("gb", "gba", "nes"):
            self.assertEqual(builder.probe_name(port), f"conformance.{port}")

    def test_existing_candidate_is_never_replaced(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "previous"
            out.mkdir()
            marker = out / "SHA256SUMS"
            marker.write_bytes(b"previous checksums")
            result = subprocess.run([sys.executable, "-B", builder.__file__, "--output", out,
                                     "--sources", tmp], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("choose a new --output", result.stderr)
            self.assertEqual(marker.read_bytes(), b"previous checksums")

    def test_android_requires_defined_text_symbols_not_names_alone(self):
        symbols = "".join(f"0000000000001000 T retro_{name}\n" for name in builder.EXPORTS)
        builder.check_exports(symbols)
        for kind in ("U", "D", "t"):
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "retro_run"):
                builder.check_exports(symbols.replace(" T retro_run", f" {kind} retro_run"))

    def test_manifest_covers_the_staged_files_and_distinguishes_static_checks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            name = "retroflux_gb_libretro_android.so"
            (root / name).write_bytes(b"candidate")
            revisions = {"retroflux-gb": "1" * 40}
            builder.manifest(root, "android-arm64", revisions)
            record = json.loads((root / "BUILD.json").read_bytes())
            self.assertEqual(record["commits"], revisions)
            self.assertIn("static only", record["checks"])
            expected = [f"{hashlib.sha256((root / f).read_bytes()).hexdigest()}  {f}"
                        for f in ("BUILD.json", name)]
            self.assertEqual((root / "SHA256SUMS").read_text().splitlines(), expected)


class PlaybackTests(unittest.TestCase):
    def test_retroarch_must_actually_read_state_and_not_shut_down(self):
        queued = '[INFO] [State] Auto-loading save state from "game.state.auto" succeeded.\n'
        loaded = queued + '[INFO] [State] Loading state "game.state.auto"\n'
        self.assertTrue(desktop_smoke.validate(loaded, reference=True, load=True))
        for log in (queued, loaded + '[Environ] SHUTDOWN', loaded + '[ERROR] failed',
                    loaded + '[State] Loading state failed'):
            self.assertFalse(desktop_smoke.validate(log, reference=True, load=True))

    def test_disabled_audio_does_not_mask_other_retroarch_failures(self):
        saved = '[INFO] [State] Auto save state to "game.state.auto" succeeded.\n'
        audio = '[ERROR] failed_to_start_audio_driver\r\n'
        self.assertFalse(desktop_smoke.validate(audio + saved, True, False))
        self.assertTrue(desktop_smoke.validate(audio + saved + audio, True, False,
                                               audio_disabled=True))
        for log in (audio, audio + saved + '[ERROR] video', audio + saved + '[Environ] SHUTDOWN',
                    audio + saved + '[State] Save failed', saved + audio.strip() + ': other'):
            self.assertFalse(desktop_smoke.validate(log, True, False, audio_disabled=True))

    def test_x11_playback_uses_the_window_input_driver(self):
        if sys.platform != 'win32':
            cfg = desktop_smoke.settings(Path('home'), False)
            self.assertIn('input_driver = "x"', cfg.splitlines())
            self.assertIn('audio_enable = "true"', cfg.splitlines())
            self.assertIn('suspend_screensaver_enable = "false"', cfg.splitlines())
            self.assertIn('desktop_menu_enable = "false"', cfg.splitlines())

    def test_retroflux_probes_are_bounded_and_headless(self):
        with tempfile.TemporaryDirectory() as tmp:
            for load, phase in ((False, 'Saved'), (True, 'Loaded')):
                output = f'{phase} state 0: test\nFrames: 120\n'.encode()
                with patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess(
                        [], 0, output, b'')) as run:
                    desktop_smoke.play(Path(tmp), 'retroflux', 'core', 'rom', False, load)
                self.assertEqual(run.call_args.args[0], [
                    'retroflux', 'run', '--core', 'core', '--headless', '--frames', '120',
                    '--system-dir', 'system', '--save-dir', 'save',
                    '--load-state' if load else '--save-state', '0', 'rom'])

    def test_retroflux_requires_requested_phase_and_frame_count(self):
        log = 'Saved state 0: test\nFrames: 120\n'
        self.assertTrue(desktop_smoke.validate(log, reference=False, load=False))
        self.assertFalse(desktop_smoke.validate(log, reference=False, load=True))
        self.assertFalse(desktop_smoke.validate(log.replace('120', '12'), False, False))

    def test_independent_control_requires_three_frames_and_an_accepted_shutdown(self):
        trace = ['run frame=0', 'poll', 'run frame=1', 'poll', 'run frame=2', 'poll',
                 'shutdown accepted=true', 'unload', 'deinit']
        self.assertTrue(desktop_smoke.control_finished(trace))
        for incomplete in (trace[:6], trace[2:], trace[:-1], trace + ['run frame=3']):
            self.assertFalse(desktop_smoke.control_finished(incomplete))

    def test_missing_control_does_not_skip_the_release_probes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for port in ('gb', 'gba', 'nes', 'snes'):
                (root / builder.probe_name(port)).touch()
            # No executables: each attempt should report a launch error, not abort the matrix.
            result = subprocess.run([sys.executable, '-B', desktop_smoke.__file__, root, root,
                                     root / 'retroarch', '--control', root / 'missing.so'],
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 1)
            self.assertIn('FAIL independent control', result.stdout)
            self.assertIn('FAIL snes retroflux', result.stdout)
            self.assertIn('FAIL snes retroarch', result.stdout)

    def test_config_uses_isolated_saves_and_one_phase_at_a_time(self):
        for load in (True, False):
            cfg = desktop_smoke.settings(Path('test directory'), load)
            self.assertIn('savestate_directory = "test directory/states"', cfg)
            self.assertIn(f'savestate_auto_load = "{str(load).lower()}"', cfg)
            self.assertIn(f'savestate_auto_save = "{str(not load).lower()}"', cfg)
            self.assertNotIn('@', cfg)


if __name__ == "__main__":
    unittest.main()
