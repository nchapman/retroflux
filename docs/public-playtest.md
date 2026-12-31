# Public playtest qualification — 0.2.0 candidates

**Qualification record, not a compatibility promise.** For v0.2.0 binaries
and corresponding source, see [downloads](releases.md). Each host, core
and platform needs a separate decision.
A successful build, a matching route and a finished game are different results.
The package results below describe historical RC1 artifacts, not the current
[private candidate layout](playtest-packaging.md) or approval for a combined
distribution. Requalify the exact libraries and frontend together.

## Starting safely

1. Start with a clean installation directory and verify the package checksum.
   Keep the old build. Back up the entire save directory **with the frontend
   closed**; use a disposable copy for testing. Do not share a live directory
   between builds or frontends. Never load an untrusted core or snapshot.
2. Keep the bundled `Cores/` next to the desktop executable. For separate
   downloads, install only the matching library and `.info` metadata. In RetroArch put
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
   still be corrupt. See [battery save recovery](autosaves.md). Other hosts have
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

At the start of qualification, five repositories had v0.1.0 releases. The root
CPU toolkit and coverage workflows passed at `4f1fbee`; guest CI passed at
GB `ffe7c8b`, GBA `7114177`, NES `3228a4f` and SNES `259d798`. No issues were
open on those four guest repositories. Genesis and PSX were local previews.
These CI results do **not** cover later local commits.

[Previous CPU campaign](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/cpu-toolkit-results.md#11-cross-core-performance-gate):
336 matched routes, 288 reset and full-context restores and 60 exercised save
ownership probes. Counts below are historical, not current candidate results
or distinct-title counts. The screening target is 600 distinct authorized
titles (100 per Nintendo core, 150 Sega, 50 PSX); report missing coverage,
never manufacture inputs to meet a quota.

| Core / state format | Routes / save probes | Candidate scope | RC1 release decision and next test |
| --- | ---: | --- | --- |
| GB/GBC v8 | 59 / 6 | Supported DMG/CGB mappers; no link or camera | Private test only. Check wall-clock restart, model selection and physical rumble. |
| GBA v4 | 50 / 29 | Standard cartridges, marked clock boards | Private test only. Verify in-game SRAM, Flash, EEPROM and clock restart separately. |
| NES v1 | 57 / 0 + [battery pilot](#nes-battery-follow-up) | NTSC mappers 0–5 and 7; two pads | Private test only. Verify visible progress after restart. No new board justified by the frozen set. |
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
CPU dependency override in the [gate](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/cpu-performance.md). Lab rebuilt the
locked release libraries in the guest checkouts. These are **not** the
separately packaged libraries. Recordings were replayed offline, not newly
played for this baseline. Routes can overlap and must not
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
non-inline Cargo declarations: the [supported matrix](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/cpu-performance.md)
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
  establish physical input or media compatibility.

### NES battery follow-up

After the baseline, an authorized model pilot on pinned FCEUmm `fb919fb`
added Kirby’s Adventure (MMC3). At frame 1,530 Kirby was airborne beside the
right wall in Vegetable Valley. The inspected recording had 1,628 distinct
video observations. Reference self-replay, the local export and the packaged
macOS NES export independently matched 3,300 frames on video, audio and AV.
The frozen `battery` compatibility plan and hashes are in the NES repository
at `c5b67fe`. No acceptance pin or RC1 binary was changed.

Reset, full-context restore, battery cold reload and save ownership passed.
The first change occurred at frame 4, during initialization. Both later
windows (691–2,590 and 1,351–3,250) also exercised save ownership and full
restore; changed RAM survived cold reload. This is not proof of completing a
stage and reopening it through the game’s file menu. Count this route once,
not once per checkpoint: **337 matched routes, zero differences or blocks**
including the baseline. Deduplicating the frozen locks’ content digests per
core gives 321 inputs: GB 50, GBA 50, NES 51, SNES 50, Sega 100 and PSX 20.
Revisions can share a title. This leaves at least 279 titles unverified
against the 600-title target.

## Private package evidence — 2026-12-21

Built from source with the original recipe on macOS ARM64 with Rust 1.99.0,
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
- **Frontend: hold public release.** Windows and physical handheld checks
  are deferred. No Android sign-off or general Linux compatibility claim.
  Missing physical audio and power-loss checks, extended player
  sessions, controller switching, historical states and RetroArch foreign
  state rejection.
  Real-time fast-forward, rewind and run-ahead are unqualified. No preview
  has RetroArch sign-off. No distribution clearance or notarization implied.

## Linux x86-64 follow-up

The same four-core vendored source archive as on macOS was rebuilt offline
on native CachyOS (glibc 2.44). All 691 checksums verified. Each Nintendo
export passed conformance, 60 headless frames and the Retroflux synthetic
slot checks (two deterministic restores, corruption rejection and 3,600
further frames). `SHA256SUMS` digest:
`1c3205f440b7725ea2f61e66068d548520da4c5d4db1705470a441ba204a9477`.

**Do not distribute the CachyOS build as a generic Linux package.** It
failed to start in Debian 13: `libm` lacked `GLIBC_2.43` and `GLIBC_2.44`.
Checksums passed there too; the failure is a runtime dependency mismatch.

Prefer the **Debian 13 build** for further testing. Built offline in an
x86-64 container on ARM64 macOS with an isolated home, it passed the same
build probes. The default container home triggered the private-path guard;
no artifact from that attempt was used. The replacement passed all 691
checksums and all four Retroflux slot checks on both Debian 13 (glibc 2.41)
and native CachyOS. `SHA256SUMS` digest:
`63343ec567b0c861800f868b649717c628e5efb4af50457fe4d5e590331705a0`.
Do not infer a minimum supported glibc from these two systems.

On Debian’s RetroArch 1.20.0 (`b2ceb50`), launching with `-L` alone in the
isolated test environment exited successfully but produced no auto-state for
any Nintendo core. `command_event_save_auto_state` in `command.c` checks
`core_info_current_supports_savestate` in `core_info.c`. Configure both
`libretro_directory` and `libretro_info_path` with the matching libraries and
`.info` files before testing. Allow the host to write its core info cache in
the installation copy, not the verified source package. Do not bypass the
host’s capability check or treat a clean exit as proof of saving.

With that installation, all four cores passed separate 120-frame save and
reload launches in RetroArch 1.20.0. Windowed Retroflux also passed all
eight launches on Debian. On Ubuntu 24.04 (glibc 2.39), the same Debian
package passed all 16 launches across Retroflux and RetroArch 1.22.2. The
first Ubuntu run failed audio initialization despite creating state files.
For the passing run, the isolated processes shared a private PulseAudio
runtime directory, socket and cookie. No log validation was disabled.
Both container tests used Xvfb and PulseAudio, not a physical display,
speakers or gamepad. CachyOS was tested headlessly only.

## Shared issues

- [#21](https://github.com/nchapman/retroflux/issues/21): empty-save recovery,
  previous generations and region-specific notices implemented in `f5956cf`.
  Temporary-directory interruption tests are not a VFAT power-loss test.
- [#20](https://github.com/nchapman/retroflux/issues/20): `f5956cf` keeps
  healthy menu audio open and ramps over 5 ms. Measure physical resume latency
  and listen on the affected handheld before closing. Throughput alone does
  not establish that the amplifier is quiet.
- [#19](https://github.com/nchapman/retroflux/issues/19): nonblocking Lab
  enhancement. [Shared profiling](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/profiling.md) documents exposure, contrasts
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
