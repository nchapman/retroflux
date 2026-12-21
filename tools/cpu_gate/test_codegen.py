# SPDX-License-Identifier: MIT
"""GNU and Apple LLVM objdump fixtures for the offline codegen comparison."""

from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

from tools.cpu_gate.codegen import inspect_pair


BINARIES = (Path('/private/base/bench'), Path('/private/worktree/bench'))
MACH = """
/private/base/bench: file format mach-o arm64

Sections:
Idx Name             Size     VMA              Type
  0 __text           000aab7c 0000000100000b00 TEXT
  1 __stubs          000003a8 00000001000ab67c TEXT
  2 __stub_helper    000003c0 00000001000aba24 TEXT
"""
ARM = """
Disassembly of section __TEXT,__text:

0000000100000b00 <bench>:
100000b00:     sub     sp, sp, #0xc0
100000b04:     stp     x20, x19, [sp, #0xa0]
100000b40:     bl      0x100002100 <bench+0x1600>
100000b4c:     b.eq    0x100000bcc <bench+0xcc>
100000b50:     tbnz    w0, #0x1, 0x100000bcc
100000b54:     blr     x8
100000b58:     br      x9
100000b5c:     ret
"""
ELF = """
bench:     file format elf64-x86-64

Sections:
Idx Name          Size      VMA               LMA               File off  Algn
 13 .text.hot     00000020  0000000000001020  0000000000001020  00001020  2**4
 14 .text         00000064  0000000000001040  0000000000001040  00001040  2**4
                  CONTENTS, ALLOC, LOAD, READONLY, CODE
"""
X86 = """
Disassembly of section .text:

0000000000001040 <bench>:
    1040:\tcall   *%rax
    1042:\tjne    1040 <bench>
    1044:\tjmp    *%rdx
    1046:\tret
"""


class CodegenTests(unittest.TestCase):
    def compare(self, *outputs):
        responses = [subprocess.CompletedProcess([], 0, stdout=out) if isinstance(out, str)
                     else out for out in outputs]
        with patch('subprocess.run', side_effect=responses) as run:
            result = inspect_pair(BINARIES)
        self.assertNotIn('/private', str(result))
        return result, run

    def test_macho_uses_text_not_stubs_and_counts_only_mnemonics(self):
        result, run = self.compare(MACH, MACH, ARM, ARM)
        self.assertEqual(result['base_bytes'], 699260)
        self.assertEqual(result['change_percent'], 0.0)
        self.assertEqual(result['static']['base'], {'calls': 2, 'branches': 3})
        self.assertIn('__text', result['static']['scope'])
        self.assertEqual(run.call_args.args[0],
                         ['objdump', '-d', '--no-show-raw-insn', '-j', '__text', BINARIES[1]])

    def test_elf_strict_growth_threshold_and_distinct_static_counts(self):
        for size, percent, warning in [('6e', 10.0, False), ('6f', 11.0, True), ('32', -50.0, False)]:
            with self.subTest(size=size):
                result, _ = self.compare(ELF, ELF.replace('00000064', '000000' + size),
                                         X86, X86 + '    1047:\tcallq  1040 <bench>\n')
                self.assertEqual(result['base_bytes'], 100)
                self.assertEqual(result['worktree_bytes'], int(size, 16))
                self.assertEqual(result['change_percent'], percent)
                self.assertIs(result['warning'], warning)
                self.assertEqual(result['static']['base'], {'calls': 1, 'branches': 2})
                self.assertEqual(result['static']['worktree'], {'calls': 2, 'branches': 2})

    def test_partial_disassembly_does_not_discard_sizes_or_report_zero(self):
        for output in ['Disassembly of section .text:', subprocess.TimeoutExpired('/private', 30)]:
            result, _ = self.compare(ELF, ELF, X86, output)
            self.assertNotIn('static', result)
            self.assertEqual(result['worktree_bytes'], 100)

    def test_bad_headers_and_tool_failures_are_path_free(self):
        for output in [FileNotFoundError('/private'), subprocess.CalledProcessError(1, '/private'),
                       ELF.replace('.text ', '.data '), ELF.replace('00000064', '00000000'),
                       ELF + ELF, MACH]:
            with self.subTest(output=output):
                result, _ = self.compare(ELF, output)
                self.assertEqual(set(result), {'unavailable'})
                self.assertTrue(result['unavailable'])


if __name__ == '__main__':
    unittest.main()
