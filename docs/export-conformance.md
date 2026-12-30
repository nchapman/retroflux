# Check a libretro export with Lab

Use `retroflux-lab conformance` to exercise the **built dynamic library** with
neutral input, no window and no audio device. For example, from the Retroflux
checkout, build and check the public Pulse test machine:

```sh
cargo build --locked --release -p retroflux-pulse-libretro
mise run lab -- conformance --core target/release/libretroflux_pulse_libretro.dylib --require-state --require-save
```

Use `libretroflux_pulse_libretro.so` on Linux or
`retroflux_pulse_libretro.dll` on Windows. Use a library built for the host.
**Only run trusted native code.** Lab loads the explicit `--core PATH` in its
own process. The library and its dependencies must honor the libretro ABI,
stop all callbacks and release session resources at deinit, and support
repeated initialization. This is not a sandbox or a timeout.

- `--content PATH` loads one file. Omit it to request no-content execution;
  Lab doesn't infer a game or a core. Both loads get separate, empty temporary
  system and save directories. No user saves or firmware are supplied.
- `--frames N` sets the main run length (1–10000, default 60). Every step
  must continue. The run must deliver software pixels and stereo samples at
  a positive sample rate. This probe isn't for video-only exports.
- `--require-state`, `--require-save` and `--require-rtc` make persistent
  state support, nonempty save RAM and nonempty RTC storage mandatory,
  respectively. Lab probes them even without the flags. A broken capture or
  restore after a positive support probe is always an error.

## What a pass means

Just before step N, Lab copies save RAM and RTC and, when supported, captures
machine state. After step N it restores the machine state alone and checks
that **current** host storage did not roll back. Then it reinstalls the
checkpoint's storage and restores the same state again. Replaying step N must
match the original step's video presentations, stereo samples, final AV mode
and resulting storage. Lab compares pixel and audio digests, ignoring row
padding and audio batch boundaries. A repeat counts like a redraw of the same
pixels. Guest writes during a step are allowed: Pulse increments save RAM on
every step. A checkpoint with no writes cannot demonstrate rollback of those
bytes. The `storage_changed` booleans for `save_ram` and `rtc` report
whether bytes differed across the checkpoint step, not whether a guest
write occurred. Missing regions also report false. Select a different N to
exercise another boundary.

Reset must preserve storage immediately. Lab steps once after reset, unloads
and deinitializes, reopens the same pinned library mapping, loads again,
steps once and closes again. Both extra probes require video and audio.
Reset and reload don't assert equivalence to a cold boot.

On success Lab writes one JSON object to stdout and exits zero. `core` and
`version` come from the export; `content` is a boolean, not a path. `frames`,
`video_frames` (new pixel submissions), `video_repeats` and `stereo_samples`
(stereo pairs) count only the main run. `pixel_format` is the last software
format received during that run. `width`, `height`, `fps` and
`sample_rate_hz` describe the configured mode at its end, not measured speed.
`state`, `save_ram` and `rtc` each report `status` (`passed` or `unsupported`)
and `bytes` captured. `unsupported_count` counts unavailable capabilities
among those three. Unsupported state means the loader couldn't offer a
persistent snapshot, not necessarily that the core lacks serialization.
`status`, `reset` and `reload` are `passed` only on complete success. Errors
exit nonzero with diagnostics on stderr instead of a pass report. Native code
can print directly to either stream; use quiet builds for automation.

This is a short self-check, not evidence of accuracy, reference parity or
RetroArch compatibility. It doesn't control [external clocks](rtc-verification.md)
or test every state or input. For checks on a chosen native route, see
[native conformance](conformance.md).

## Generate RetroArch metadata

Use the [Pulse declaration](../cores/pulse-libretro/core-info.toml) as a
minimal example. With the release build above:

```sh
mise run lab -- core-info --core target/release/libretroflux_pulse_libretro.dylib --metadata cores/pulse-libretro/core-info.toml --output-dir target
```

This loads trusted native code **in process** to read `retro_get_system_info`.
Lab checks `expected_name` against the exported name and takes the version,
content extensions and full-path requirement from that library. It writes
`target/retroflux_pulse_libretro.info`, replacing the previous file only
after validation. The output directory must already exist. Pair this with
`retroflux_pulse_libretro.dylib`, `.so` or `.dll` (drop Cargo's `lib` prefix).
Do not try to execute an Android library on the desktop or assume two builds
have identical metadata without checking them.

- Required: `id` (lowercase ASCII letter followed by lowercase letters,
  digits or underscores, at most 64 characters total; Lab appends `_libretro`),
  `expected_name`, `display_name`, `systemname`, `supports_no_game` and
  `savestate`. The last two are booleans declared by the port, not inferred.
- With `savestate = true`, the optional `savestate_features` string must
  match the port's `Emulator::STATE_SUPPORT`: `"basic"` (`StateSupport::Basic`,
  ordinary saves), `"serialized"` (`Serialized`, complete local temporary
  snapshots) or `"deterministic"` (`Deterministic`, portable replay
  across peers). Declare this manually: `retro_get_system_info` has no field
  for the level. Check [RetroArch's rewind and runahead limits](sdk-execution.md#retroarch-compatibility).
  With `savestate = false`, omit `savestate_features`.
- Optional: `manufacturer`, `systemid`, `license`, string arrays `authors`
  and `database`, and one `[[firmware]]` table per file with `name`,
  `description` and a boolean `required`. Use simple filenames, not paths.
  Don't distribute firmware with a core.
- The manifest is limited to 64 KiB. String values must be nonempty, trimmed,
  at most 512 UTF-8 bytes and free of control characters, double quotes,
  backslashes, `#` and `|`. Lab supplies list separators.

For `savestate = true`, Lab and release builds explicitly write
`savestate_features = "basic"` unless the manifest specifies a level.
The level is optional in the manifest, **not** in the generated `.info` file
when saves are enabled. [The packager](../tools/package_core.py) rejects a
missing level. Regenerate older files with `retroflux-lab core-info`: RetroArch
[defaults missing or unrecognized levels to deterministic](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_info.c#L1854-L1882)
and [normally requires that level for netplay](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_info.c#L2847-L2861).

Review the declarations against real behavior and distribution rights before
shipping. An `.info` file neither grants a license nor registers the core in
RetroArch's Core Downloader.
