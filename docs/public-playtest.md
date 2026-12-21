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

| Core / state format | Routes / save probes | Candidate scope | RC1 release decision and next test |
| --- | ---: | --- | --- |
| GB/GBC v8 | 59 / 6 | Supported DMG/CGB mappers; no link or camera | Private test only. Check wall-clock restart, model selection and physical rumble. |
| GBA v4 | 50 / 29 | Standard cartridges, marked clock boards | Private test only. Verify in-game SRAM, Flash, EEPROM and clock restart separately. |
| NES v1 | 57 / 0 | NTSC mappers 0–5 and 7; two pads | Hold. Obtain a battery-backed route. No new board justified by the frozen set. |
| SNES v2 | 50 / 1 | Plain NTSC LoROM/HiROM | Hold. Test width changes on screen and more saves. PAL excluded; DSP-1 requires separate work, not a fallback to plain ROM. |
| Genesis/SMS/GG v2 | 100 / 6 | Standard NTSC-U carts, no Sega CD | Private preview only. Clear distribution terms; exercise both 3/6-button ports and Genesis SRAM. |
| PSX v6 | 20 / 18 | Single-disc NTSC-U, US BIOS, digital input | Private preview only. Verify second pad/card, BIN/CUE and live AV changes in both hosts. |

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

### Locked tests and review

`mise run check` passed in all seven workspaces. Counts below are the locked
workspace test phase only (passed / ignored, zero failures), not sums across
feature reruns. Sega and PSX used `--all-features` for this phase.

| Root | GB | GBA | NES | SNES | Sega | PSX |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,005 / 26 | 458 / 4 | 277 / 0 | 223 / 0 | 250 / 1 | 175 / 0 | 260 / 5 |

Independent reviews covered the changes. The CPU gate review flagged
non-inline Cargo declarations: the [supported matrix](cpu-performance.md)
requires a single-line inline dependency, not arbitrary Cargo TOML. All six
pins meet that constraint. Recheck it on any new pin.

- Regression tests covered interrupted save rotation, external edits during
  publication, independent RAM/RTC recovery, menu stream retention, device
  loss and reopening, and rapid pause ramps. Nonempty wrong-size saves still
  require manual repair; an empty file is not proof of recoverable progress.
- An SDK opt-in preserves a session after an atomic rejection. Never assume
  a third-party decoder is atomic. The generic host can stop after a failed
  load to avoid committing a partially restored machine. Tests covered
  partial mutation detection, controller subclasses, optional rumble,
  option fallback, memory ownership and live mode rejection.
- Guest regressions include MBC3 rollover, GPIO and keypad IRQ selection,
  DMC restart, SNES battery preservation, six-button timeout, independent
  PSX sockets, unsafe CUE rejection and BIOS diagnostics. These tests do not
  establish physical input or media compatibility. No additional screening
  was authorized. Even if every matched route represented a different title,
  at least 264 of the 600 target titles would remain unverified.

## Private package evidence — 2026-12-21

[Built from source](playtest-packaging.md) on macOS ARM64 with Rust 1.99.0,
root `c391cfc` (including its SDK and Lab) and the six guest revisions above.
The two sets are independent: never substitute libraries between them.
`BUILD.json` pins the inputs; verify `SHA256SUMS` before checking its entries.

| Set | Entries checked | SHA-256 of `SHA256SUMS` |
| --- | ---: | --- |
| Four Nintendo cores + Pulse | 691 | `3328c6ec3608ec5c55f03b653ab9c5b5a744ad1544294df465207d0b67cbc88a` |
| Same scope plus private previews | 724 | `d4818537aebfeddd8c212812e52b80c212e2472efc2869f538a8787a69b00e4d` |

- A second build from each verified vendored archive with an empty Cargo
  home passed the build probes and all its own checksums. The frontend, Lab,
  source and metadata were identical. All five first-set and seven second-set
  dynamic libraries differed in bytes. The build works offline; it does **not**
  reproduce identical binaries. Retain the original manifests and qualify
  replacements separately.
- Packaged Lab replayed the Nintendo exports from the first set and only
  Sega and PSX from the second. The table above was reproduced: 336 matches,
  1,182,119 frames, zero differences or blocks, 288 reset/full restores and
  60 save-discovery ownership checks. This adds no new routes.
- Retroflux, first set: each Nintendo export saved slot 2, loaded it in two
  fresh processes and produced identical slot 3 and persistent files. A
  checksum-damaged slot failed without changing the checked files. The next
  launch could still use slot 2. Each core then ran 216,000 headless frames
  and restored the resulting slot 4 in a fresh process. Separately, each
  rejected slots from all three other cores and an unknown envelope version
  without changing any files in the test save directory, then accepted its
  original slot. These are synthetic cartridges, not in-game save tests or
  evidence of migration from a historical build.
- RetroArch 1.22.2 (`69a4f0ea`), first set: each Nintendo export completed
  two 120-frame launches with Metal, RGUI, Cocoa input and audio disabled.
  Checked a nonempty auto-state, success logs and the loading operation on
  restart. No state errors. Null-video attempts timed out; do not count
  those configurations as passing. No controller or listening claim.
- **Frontend: hold public release.** No Windows, Linux, Android or handheld
  RC1 sign-off. Missing physical audio and power-loss checks, extended player
  sessions, controller switching, historical states and RetroArch foreign
  state rejection.
  Real-time fast-forward, rewind and run-ahead are unqualified. No preview
  has RetroArch sign-off. No distribution clearance or notarization implied.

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
