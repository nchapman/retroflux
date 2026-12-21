# Public playtest qualification — 0.2.0 candidates

**Not a download or a compatibility promise.** [0.1.0](releases.md) remains
the public release. Each host, core and platform needs a separate decision.
A successful build, a matching route and a finished game are different results.

## Starting safely

1. Start with a clean installation directory and verify the package checksum.
   Keep the old build. Back up the entire save directory **with the frontend
   closed**; use a disposable copy for testing. Do not share a live directory
   between builds or frontends. Never load an untrusted core or snapshot.
2. Install only the matching library and `.info` metadata. In RetroArch put
   these in the configured cores and core info directories respectively.
   Select the core, then open your own supported content. For PSX supply the
   required US BIOS separately in the system directory. No media is supplied.
3. Test an in-game save first. Quit cleanly, restart the process and load it
   in-game before trying a state slot. A state saves execution, not a backup
   of cartridge RAM, clock or memory card. Returning to an older slot should
   not replace newer persistent bytes; subsequent gameplay can still write them.
4. To upgrade, keep a copy of the old save and corresponding clock or card.
   Prefer in-game saves. Don't carry machine states between builds unless that
   exact migration has been verified. In particular, GBA v4 snapshots reject
   v3; the GBA clock advances with emulated cycles, not time spent closed.
5. If an empty save is reported, stop and preserve the files. Retroflux can
   recover a checked previous generation or use the core's initial contents.
   It refuses malformed nonempty images. A raw save of the right size can
   still be corrupt. See [autosave recovery](autosaves.md). Other hosts have
   their own policies. Never test power loss with the only copy of a save.

## Compatibility tracker

Use the [playtest report](../.github/ISSUE_TEMPLATE/playtest.yml) for a specific
failure. Track one row per game revision, core build and host/platform, linking
only public issues. Use **untested**, **does not boot**, **in-game, blocked**,
**playable with issues** or **playable**. Record the last observed event and
frame or elapsed time. Record cold save reload separately. A menu alone is not
gameplay. Leave private filenames, assets, recordings and machine paths out.

| Game / region / revision | Core build | Host / OS | Status | Last event | Cold save reload | Issue |
| --- | --- | --- | --- | --- | --- | --- |
| No public candidate reports yet | — | — | Untested | — | — | — |

## Baseline and decisions

The five public repositories have v0.1.0 releases. At inventory, the root
CPU toolkit and coverage workflows passed at `4f1fbee`; guest CI passed at
GB `ffe7c8b`, GBA `7114177`, NES `3228a4f` and SNES `259d798`. No issues were
open on those four guest repositories. Genesis and PSX are local previews.
These CI results do **not** cover later local commits.

[Previous CPU campaign](cpu-toolkit-results.md#11-cross-core-performance-gate):
336 matched routes, 288 reset and full-context restores and 60 exercised save
ownership probes. Counts below are historical, not current candidate results
or distinct-title counts. The screening target is 600 distinct authorized
titles (100 per Nintendo core, 150 Sega, 50 PSX); report missing coverage,
never manufacture inputs to meet a quota.

| Core | Routes / save probes | Candidate scope | Decision pending qualification |
| --- | ---: | --- | --- |
| GB/GBC | 59 / 6 | Supported DMG/CGB mappers; no link or camera | Hold for packaged RTC, rumble and restore checks |
| GBA | 50 / 29 | Standard cartridges, marked clock boards | Hold for save-type restart and new clock replay |
| NES | 57 / 0 | NTSC mappers 0–5 and 7; two pads | Hold for real battery coverage; synthetic tests aren't a substitute |
| SNES | 50 / 1 | Plain NTSC LoROM/HiROM | Hold for geometry and broader battery checks; no PAL or DSP-1 claim |
| Genesis/SMS/GG | 100 / 6 | Standard NTSC-U carts, no Sega CD | Hold for distribution review, six-button and Genesis save checks |
| PSX | 20 / 18 | Single-disc NTSC-U, US BIOS, digital input | Hold for card, media, controller and mode-change checks |

Genesis Plus GX terms restrict commercial use and require corresponding
source for redistributed modifications. Do not include this core in a public
bundle without reviewing the specific terms and shipped dependencies. SNES
uses GPL-2.0-only with a separate MIT starter notice; do not ship the external
Snes9x reference. Keep all notices and verify the actual source bundle.

## RC1 verification on macOS ARM64

`mise run cpu:verify -- --base 4f1fbee --trusted-local --jobs 6 --json`
passed using SDK/Lab `5f0edbb`, frontend tree `4997753` and the prerelease
CPU dependency override in the [gate](cpu-performance.md). Lab rebuilt the
locked release libraries in the guest checkouts. These are **not** the
separately packaged libraries. Recordings were replayed offline, not newly
played. No additional titles were recorded. Routes can overlap and must not
be counted as distinct titles toward the 600-title target.

| Guest revision | Matched routes | Frames | Acceptance reset + full restore | Save ownership exercised |
| --- | ---: | ---: | ---: | ---: |
| GB `8d0c8e9` | 59 | 289,663 | 11 | 6 |
| GBA `157a58a` | 50 | 148,680 | 50 | 29 |
| Sega `ec13b53` | 100 | 214,720 | 100 | 6 (SMS/GG only) |
| NES `be09d7a` | 57 | 307,776 | 57 | 0 |
| SNES `d5be8d5` | 50 | 106,560 | 50 | 1 |
| PSX `8f711b9` | 20 | 114,720 | 20 | 18 |
| **Total** | **336** | **1,182,119** | **288** | **60** |

Zero route differences or blocks. Skipped probes are not passes. Save
ownership checks use the save-discovery pass, not the sum of repeated probes.
No NES acceptance cartridge declares a battery. Do not infer in-game saving
from cold byte restoration alone. For PSX, leave port 2 and card 2 disabled
for this baseline. Use a separate directory and migrate a copy before enabling
the second card (256 KiB instead of 128 KiB); v6 states reject v5.

The serial CPU comparison kept guest code fixed and varied the toolkit.
Of 34 measurements, 28 passed and six were watch items, with no confirmed
regression. Watch: irregular-byte +2.50%, GB LCD-on halt +1.68%, GBA mode 3
+2.74% and ARM IWRAM +2.85%, Sega 68000 effective addresses +1.73% and the
Genesis sample route +1.98%. This does not benchmark all changes relative
to the previous guest releases. The release audio pipeline ran at 294–601×
real time; no amplifier or listening measurement was made.

## Shared issues

- [#21](https://github.com/nchapman/retroflux/issues/21): empty-save recovery,
  previous generations and region-specific notices implemented in `f5956cf`.
  Temporary-directory interruption tests are not a VFAT power-loss test.
- [#20](https://github.com/nchapman/retroflux/issues/20): `f5956cf` keeps
  healthy menu audio open and ramps over 5 ms. Measure physical resume latency
  and listen on the affected handheld before closing. Throughput alone does
  not establish that the amplifier is quiet.
- [#19](https://github.com/nchapman/retroflux/issues/19): nonblocking Lab
  enhancement. [Shared profiling](profiling.md) documents exposure, contrasts
  and drill-downs. GBA has drill-downs but still needs integrated windowed
  samples, alternating paired profile capture and detailed cause counters.
  Keep open; a benchmark comparison is not a paired profile capture.

## Host sign-off

For each checksum, record the core revision, SDK pin, snapshot version, host
version, device, date and result. Require clean installation and start, both
supported controller ports, live vs restart options, stable memory, audio,
mode switching, pause, reset, state slots and in-game saves across process
restart. Test repeated switching, fast-forward and long sessions. Reject
foreign and damaged states without losing a working session on audited atomic
cores. Check restoration with matching persistent inputs separately from the
newer-save test. Do not infer rewind, run-ahead, netplay or achievement support
from serialization alone. No such extension is qualified by this baseline.

Test packaged libraries in Retroflux and RetroArch on macOS ARM64, Windows
x86-64 and Linux x86-64 before advertising those combinations. Android ARM64
RetroArch, native Android GB and handheld builds need separate device evidence.
Withhold unsupported or unavailable combinations. Keep remote publication,
new public repositories, tags and issue closures behind explicit approval.
