# SPDX-License-Identifier: MIT
"""Count the host instructions of a process, which repeat where times do not."""

import platform
import re
import subprocess
import threading

TIMEOUT = 600
ARM = 'armv7-unknown-linux-gnueabihf'


def _run(command):
    done = subprocess.run(command, capture_output=True, text=True, timeout=TIMEOUT)
    if done.returncode:
        raise ValueError(f'{command} failed:\n{done.stderr[-2000:]}')
    return done


def _find(pattern, text):
    match = re.search(pattern, text)
    # A virtual machine can lack the counter, and then says zero.
    count = int(match[1].replace(',', '')) if match else 0
    if not count:
        raise ValueError(f'no instruction count in:\n{text[-2000:]}')
    return count


class Darwin:
    """The processor's own counter. It includes the kernel, so runs differ a bit."""

    enough = 40_000_000
    trials = 3
    # Rounds to leave out of the difference, with starting up and generating code.
    first = 8
    # Of the processors, one in so many. A busy machine disturbs the count.
    share = 2

    def run(self, binary, args):
        return _run([binary, *args]).stdout

    def count(self, binary, args):
        text = _run(['/usr/bin/time', '-l', binary, *args]).stderr
        return _find(r'(\d+)\s+instructions retired', text)


class Valgrind(Darwin):
    """Counts exactly, also on hosted machines without counters."""

    enough = 1_000_000
    trials = 1
    share = 1

    def count(self, binary, args):
        # Generated code changes, and so has to be looked at again.
        text = _run(['valgrind', '--tool=cachegrind', '--cache-sim=no', '--smc-check=all',
                     '--cachegrind-out-file=/dev/null', binary, *args]).stderr
        return _find(r'I\s+refs:\s+([\d,]+)', text)


class Emulated:
    """Has the emulator name each instruction of a 32-bit ARM program."""

    enough = 100_000
    trials = 1
    share = 1
    first = 1
    command = ('qemu-arm', '-L', '/usr/arm-linux-gnueabihf')

    def run(self, binary, args):
        return _run([*self.command, binary, *args]).stdout

    def count(self, binary, args):
        trace = subprocess.Popen(
            [*self.command, '-one-insn-per-tb', '-d', 'exec,nochain', binary, *args],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        limit = threading.Timer(TIMEOUT, trace.kill)
        limit.start()
        with trace:
            # Each line has one of these, and no piece of the output splits it.
            pieces = iter(lambda: trace.stderr.read(1 << 20), b'')
            count = sum(piece.count(b'[') for piece in pieces)
        limit.cancel()
        if trace.returncode or not count:
            raise ValueError(f'{binary} {args} failed after {count} instructions')
        return count


def counter(target=None):
    if target:
        if target != ARM:
            raise ValueError(f'can only emulate {ARM}')
        return Emulated()
    system = platform.system()
    if system not in ('Darwin', 'Linux'):
        raise ValueError(f'cannot count instructions on {system}')
    return Darwin() if system == 'Darwin' else Valgrind()
