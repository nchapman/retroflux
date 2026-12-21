# Native playback and 0.2.0 qualification

**Private validation only.** A native session runs a Rust `Emulator` through
`NativeSession`, not through a dynamically loaded core. The player, menu,
settings, video, audio, state slots and save-file code are shared. The external
libretro path stays available. A match between two builds of the same machine
does not establish accuracy against an independent reference.

## Play on a Mac

Open **Retroflux.app**, choose a game, and click **Play**. Esc closes the game
and returns to the picker. Cancel the picker to quit. Use the arrow keys to
move, Z/X and A/S for the face buttons, Q/W for shoulders, Return for Start
and right Shift for Select. P opens the menu. On Mac keyboards you may need
Fn with F2 (save) or F4 (load).

**Show Saves** opens `~/Library/Application Support/Retroflux/Playtest/Saves`.
Keep this folder when replacing the app. For the PSX preview, place your own
matching `scph5501.bin` in its `system` subfolder. No games or BIOS are bundled.
This local Apple silicon build is ad-hoc signed, not notarized or cleared for
redistribution. See [packaging](playtest-packaging.md#finder-playtest) to rebuild.

## Choose a build

```sh
cargo build --release --locked -p retroflux --features nintendo
target/release/retroflux run --native --save-dir ./test-saves game.gba
target/release/retroflux run --help
```

Use only trusted checkouts. Cargo needs the pinned guest Git objects even for
optional dependencies when resolving the workspace. Until these commits are
published use authorized local mirrors or the private vendored source bundle;
for the latter follow `REBUILD.txt` with `--frozen`. Do not publish these
binaries or assume a combined application has just the SDK's license.

- Build `-p retroflux` alone for Pulse and external libretro. Select `gb`,
  `gba`, `nes`, `snes` or `nintendo` (all four). Features are additive across
  packages in a single Cargo invocation. `run --help` lists the actual formats.
- [Android](android.md) and [handheld](handheld.md) retain GB/GBC and Pulse;
  `nintendo` adds the other three. Handheld can add just `nes`. Menus list
  the compiled extensions. Controls prioritize each port's descriptors.
- Private source staging adds `sega` and/or `playstation` only for selected
  preview projects. `full` includes Nintendo plus the selected previews.
  Staging uses sibling paths, never a runtime search for plugins. Genesis
  redistribution remains blocked; review GPL obligations including GB and SNES.

Use raw cartridges or, on desktop, a ZIP with one supported cartridge.
Desktop reads the member in memory. Raw and zipped copies share battery and
state files when the bytes match; per-game settings use the selected file.
Don't zip disc images. Use `.md` or `.gen` for Genesis, `.sms`
or `.gg` for the other Sega systems. For PSX put the pinned `scph5501.bin`
under `system/` in the save directory. Use CHD or CUE with its sibling tracks.
When both previews are enabled raw `.bin` is ambiguous and not selectable.
The mounted disc identity and card byte count separate save and state files.
Changing the second card option requires saving the setting and relaunching;
it does **not** migrate the first card. Back up existing data first.

Desktop native playback opens a window. Press F1 or P for the menu, F2 to
save, F4 to load, F6/F7 to change slot, F for fullscreen and Esc to exit.
Keyboard input joins the first pad. Desktop samples up to four pads; individual
cores can support fewer. Android and handheld submit one pad. Focus loss clears
input without dismissing a user pause. For external libraries, headless runs,
recording and CLI option overrides continue to use `run --core PATH`.

## Evidence and release decision

On macOS ARM64, Rust 1.99.0, the [offline comparison](native-parity.md) used
the [RC1 packaged exports](public-playtest.md) and the same guest revisions,
except for NES's battery evidence commit `c5b67fe` and PSX's mounted-disc
identity API `fe830e6`. The packaged NES and PSX exports remain `be09d7a` and
`8f711b9`. Each native route starts fresh. The reference
column joins existing packaged Lab results (337 routes including the battery
pilot) with 18 additional frozen diagnostic comparisons using the same exports.
It is **not** a separate direct native/reference harness. Counts are routes,
not unique games. Live suites are excluded.

| Guest | Native vs export | Export vs reference | Native frames | Standalone desktop bytes |
| --- | ---: | ---: | ---: | ---: |
| GB/GBC | 68/68 | 68/68 | 532,990 | 15,034,288 |
| GBA | 55/55 | 55/55 | 229,480 | 14,860,912 |
| NES | 58/58 | 58/58 | 311,076 | 14,793,088 |
| SNES | 54/54 | 53/54 | 184,860 | 15,079,984 |
| Sega | 100/100 | 100/100 | 214,720 | 14,853,824 |
| PSX | 20/20 | 20/20 | 114,720 | 15,578,192 |
| Total | 355/355 | 354/355 | 1,587,846 | — |

**Hold SNES:** `tas-snes` / `tas-contra-iii` diverged at frame 5,594,
pixel (120, 24), reference `#000000`, export `#002818`. Reproduce with
`retroflux-lab suite run --suite tas-snes --case tas-contra-iii` in the
configured guest. This is a two-player diagnostic outside acceptance. The
unchanged packaged export reproduces the discrepancy independently of the
new UI. Native agrees with the export, not the reference. Investigate in the
SNES guest; don't count it as a pass or change the frozen inputs.

PSX initially differed on raw AV width at step 1 on all 20 routes. Its export
intentionally fixes the viewport; [the measurement contract](native-parity.md#what-is-measured)
explains the projection. This is not byte-identical raw AV metadata.

With vendored dependencies and fresh Cargo home, release desktop builds were
14,495,360 bytes for Pulse alone, 16,273,600 for Nintendo and 17,704,096 for
all six. Per-guest columns include Pulse and the host; they are not additive.
The offline build also included Lab and the Pulse export. A desktop window
with an empty Pulse cartridge exited with the worker's size error. This tests
failure and teardown, not interactive play. ARM64 Android release Clippy and
host-side library tests do not establish device performance.

The full-profile parity worker SHA-256 was
`6af13388039049573e982ca806e3e7f631c567acf7b9d9ef7bf82c3ef85ef840`.
After the parallel replay, one serial run of the shortest acceptance route
per guest (first in project order for ties) gave these mean microseconds per
step. Native ran first. These single samples include capture and may overlap
other host work; don't infer an ABI speedup or use these as regression limits.

| Guest | Steps | Native µs | Export µs |
| --- | ---: | ---: | ---: |
| GB | 1,152 | 32.08 | 32.14 |
| GBA | 1,920 | 221.60 | 217.05 |
| NES | 1,920 | 57.26 | 57.17 |
| SNES | 1,920 | 321.80 | 350.87 |
| Sega | 1,350 | 513.79 | 526.21 |
| PSX | 4,680 | 1,116.99 | 1,120.44 |

All 27 private native library tests passed including the three opt-in tests:

- `RETROFLUX_NATIVE_PROBES`: original `conformance.{gb,gba,nes,sfc}` fixtures;
  switch systems twice, pause, save, reset and restore across worker restarts.
- `RETROFLUX_SEGA_PROBES`: `conformance.{md,sms,gg}` from local cartridges;
  same state and relaunch checks. Keep this directory outside the checkout.
- `RETROFLUX_TEST_DISC` and `RETROFLUX_TEST_BIOS`: missing firmware rejection,
  independent 128/256 KiB card images and slot restoration after switching back.

Run with `cargo test --frozen --release -p retroflux-native --features full --lib -- --include-ignored --test-threads=1`
in the corresponding private source tree. These are lifecycle checks, not
proof of in-game saves, real controllers or sustained frame pacing.

## Private macOS package

The subsequent full build at `5a75ed2` used the [private package recipe](playtest-packaging.md)
with the native guest revisions above, including NES `c5b67fe` and PSX
`fe830e6`. All 724 SHA-256 entries verified. The packaged `run --help` listed
all six systems and excluded ambiguous BIN. Repeating the comparison with
these newly built exports matched the same 355 routes and 1,587,846 frames.
This is a second native/export pass, not a second reference campaign.

| Artifact | SHA-256 |
| --- | --- |
| Vendored source | `2561494d6d9e5cc640ad833451687eaaf9ac76a45eeefbef3335537d8a4a0111` |
| macOS ARM64 desktop | `537ae0bab633c78fcde2a615ec804e87aae83721fde6c26b705b0eea774070f2` |

**No release approval for any core.** Still required: investigate the SNES
difference, test interactive windows and physical devices, qualify long-session
pacing, memory and audio, repeat distribution checks with the actual final
artifacts on each target, and resolve source and license obligations. Earlier
Linux results apply to the prior exports, not the new native binary.
