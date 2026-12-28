#!/usr/bin/env python3
"""Bridge retroflux.capture.v1 to the recording-driven GB bus trace tools.

Set absolute paths in a trusted launcher: RF_LAB and RF_GAMBATTE_TRACE for
reference, RF_GB_RFT for candidate. Use the rft example from the same build
as the candidate. For old rft builds set RF_GB_LEGACY to the compiled
legacy.rs helper to transcode .rfr to a temporary, checksum-verified .rfm.
Neither tool loads the requested library or applies core options. Use only
with compatible builds and settings (see README.md).
"""

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import zipfile

# Share the budget across conversion and tracing; allow time for cleanup
# before Lab's outer 60-second deadline.
DEADLINE = time.monotonic() + 55


def executable(name):
    path = os.environ.get(name, "")
    if not os.path.isabs(path):
        sys.exit(f"Set {name} to a trusted absolute executable path")
    return path


def cartridge(content, directory):
    if content.suffix.lower() in {".7z", ".zst"}:
        sys.exit("Expected an uncompressed cartridge or a ZIP")
    if content.suffix.lower() != ".zip":
        return content
    # Frozen GB suites use single-cartridge archives. Never extract by name.
    with zipfile.ZipFile(content) as archive:
        files = [entry for entry in archive.infolist() if not entry.is_dir()]
        if len(files) != 1 or not 32768 <= files[0].file_size <= 8 * 1024 * 1024:
            sys.exit("Expected one 32 KiB to 8 MiB cartridge in the ZIP")
        rom = directory / "cartridge.gb"
        rom.write_bytes(archive.read(files[0]))
        return rom


def run(command, stage):
    # Keep tool banners and potentially private path diagnostics off the wire.
    with subprocess.Popen(
        command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, start_new_session=True,
    ) as process:
        try:
            status = process.wait(timeout=DEADLINE - time.monotonic())
        except (subprocess.TimeoutExpired, KeyboardInterrupt, SystemExit):
            # The reference tracer itself runs an adapter. Stop both.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            sys.exit(f"GB {stage} timed out or interrupted")
        if status:
            sys.exit(f"GB {stage} failed (exit {status})")


def capture(request, directory):
    if not isinstance(request, dict) or request.get("schema") != "retroflux.capture.v1":
        sys.exit("Expected a retroflux.capture.v1 request")
    if request["side"] == "reference":
        command = [executable("RF_LAB"), "trace", "--adapter", executable("RF_GAMBATTE_TRACE")]
    elif request["side"] == "candidate":
        command = [executable("RF_GB_RFT")]
    else:
        sys.exit("Expected reference or candidate")
    if request["mode"] not in ("dmg", "cgb"):
        sys.exit("Expected dmg or cgb mode")
    for key in ("content", "recording"):
        if not isinstance(request[key], str) or not os.path.isabs(request[key]):
            sys.exit(f"GB capture requires an absolute {key} path")
    for key in ("first_frame", "event_count"):
        if type(request[key]) is not int or request[key] < 1:
            sys.exit(f"Expected a positive integer for {key}")

    recording = request["recording"]
    if request["side"] == "candidate" and "RF_GB_LEGACY" in os.environ:
        legacy = directory / "input.rfm"
        run([executable("RF_GB_LEGACY"), recording, legacy], "recording conversion")
        recording = legacy

    output = directory / "bus.rft"
    command.extend([
        "--model", request["mode"],
        "--bus-events", str(request["event_count"]),
        "--replay-input", recording,
        "--from-frame", str(request["first_frame"]),
        "--output", output,
        cartridge(Path(request["content"]), directory),
    ])
    run(command, request["side"])
    with output.open("rb") as trace:
        shutil.copyfileobj(trace, sys.stdout.buffer)


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("Expected a capture request on stdin, no arguments")
    try:
        with tempfile.TemporaryDirectory() as tmp:
            capture(json.load(sys.stdin), Path(tmp))
    except (KeyError, ValueError, OSError, RuntimeError, zipfile.BadZipFile):
        sys.exit("Invalid capture request or unreadable GB capture files")
