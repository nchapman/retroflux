# Known differences from RetroArch

Use this log when a core behaves differently or when changing a host policy.
It covers the libretro compatibility reviews, not every feature in either
frontend. See the [capability tiers](compatibility.md#optional-libretro-features-by-decision-difficulty)
for features we don't implement yet.

**Baseline:** [RetroArch 1.22.2, `69a4f0e`](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
and [libretro.h, `ae22deb`](clean-room.md#libretro-api-1). Unless marked
**observed**, comparisons are against source, not a claim about every build.
`runloop.c` line numbers refer to that RetroArch pin. Local tests establish
Retroflux behavior, not parity. Keep the rationale and revisit condition with
each entry; when closing one, link the regression test or paired observation.

Jump to [timing and audio](#timing-and-audio) · [performance and capabilities](#performance-and-capability-reporting) ·
[content and persistence](#content-discs-and-persistence) · [options and input](#options-input-and-presentation) ·
[release observations](#observed-release-differences).

## Timing and audio

- **`GET_TARGET_SAMPLE_RATE` — no invented default.** RetroArch starts with
  a configured target and updates it on device negotiation. Retroflux's loader
  returns false without touching the output until a host supplies a rate
  via [`set_target_sample_rate`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs).
  The [worker](../crates/retroflux-frontend/src/playback/worker.rs) supplies the
  negotiated output rate, preserving it across mute and fast-forward. Headless recording and
  replay expose no target. Revisit if we add a configured rate or record an
  output profile. Check the [target-rate tests][env],
  [headless output](../apps/retroflux/tests/report.rs) and [rate sources](clean-room.md#optional-host-queries).
- **`GET_TARGET_REFRESH_RATE` and `GET_THROTTLE_STATE` — display-independent clock.**
  RetroArch can fall back to a configured refresh rate and report a vsync
  cap. We have no display target and don't pace core calls by presentation.
  Normal playback reports current core FPS (zero before AV setup); headless
  is unblocked. Losing audio alone doesn't change the clock mode. We don't
  report rewind or slow motion. Revisit when a
  [playback clock](../crates/retroflux-runtime/src/clock.rs) actually uses
  those modes or a monitor target. See `runloop.c:3223–3358` and [tests][env].
- **`SET_FASTFORWARDING_OVERRIDE` — applied speed only.** RetroArch queues
  overrides and multiplies FPS by the effective ratio for the throttle
  query, even though its limiter treats ratios below one as unlimited.
  We report zero Hz for unlimited speed, not a fractional slowdown. We
  accept overrides in live realtime play, not in headless mode or during
  desktop recording or replay. Revisit with a recorded speed timeline or a changed limiter.
  See `runloop.c:3205–3277,4450–4471`, [speed controls](../crates/retroflux-frontend/src/playback/worker/transport.rs) and [tests][env].
- **`GET_AUDIO_VIDEO_ENABLE` — requested output, not active devices.**
  RetroArch considers driver and suspension flags (`runloop.c:3110–3147`).
  We still count source samples and pictures when muted or headless, so
  both bits stay set even without a sample-rate target. Revisit if we skip
  output during speculative runs. See the [diagnostic core](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/capabilities.rs).
- **`GET_EXECUTION_PHASE` — newer than the reference.** We answer null
  probes and report retained frames per the [header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2494-L2504).
  Playing recorded input isn't correcting a previous frame. Revisit this
  and normal savestate context together before adding rollback or runahead.
  See [headless checks](../apps/retroflux/tests/report.rs) and [tests][env].

## Performance and capability reporting

- **`GET_PERF_INTERFACE` — clocks and CPU flags.** RetroArch's epoch, tick
  units and flags vary by platform. We use one monotonic epoch, nanosecond
  ticks and microseconds, not wall time. Our x86 and AArch64 masks are
  conservative, not bit-for-bit matches; other architectures report zero.
  Revisit individual flags with a dispatch test on the target CPU and OS,
  not just a header constant. See [upstream detectors](clean-room.md#optional-host-queries) and [our detector][perf].
- **Performance counters and `SET_PERFORMANCE_LEVEL`.** RetroArch keeps a
  bounded pointer list, conditionally counts and can print totals. We retain
  no pointers or identifiers, so there is no registry limit. Only registered
  counters accumulate, even with logging off; `perf_log` is silent. The
  advisory level is session metadata, not a warning or a speed setting.
  Revisit with a profiling UI that can consume owned snapshots safely.
  See `runloop.c:365–401,1327–1349,1926–1933`, [registration][perf] and [tests][env].
- **`SET_SUPPORT_ACHIEVEMENTS`.** With achievements compiled in, RetroArch
  [assumes support until told otherwise](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4762-L4766).
  We preserve absent, explicit false and explicit true separately and run
  no service. Revisit defaults only with a service and a validated memory
  source. See [declaration tests][env].
- **`GET_JIT_CAPABLE`.** RetroArch generally says yes outside its iPhone
  check. We decline the query rather than claim unverified permission.
  Revisit per platform with a reliable [capability check](clean-room.md#optional-host-queries).

## Content, discs and persistence

- **ProSystem 1.3e — boot the cartridge.** RetroArch supplies the configured
  system or content directory and passes the state to the core (`runloop.c:1935–1976,7943–7957`).
  ProSystem `8a88014` [loads the optional BIOS](https://github.com/libretro/prosystem-libretro/blob/8a88014287c7a01cd568067e5a557d0a2b2a051f/core/libretro.c#L579-L590)
  [instead of the cartridge at reset](https://github.com/libretro/prosystem-libretro/blob/8a88014287c7a01cd568067e5a557d0a2b2a051f/core/ProSystem.c#L61-L66).
  [Ordinary restore](https://github.com/libretro/prosystem-libretro/blob/8a88014287c7a01cd568067e5a557d0a2b2a051f/core/ProSystem.c#L286-L308)
  restores the PC and bank but not that mapping. **Observed** with a local
  macOS build, a synthetic 4 KiB cartridge incrementing RAM and a looping
  test BIOS at the same address: after one hidden step, restore succeeded
  but the BIOS opcode remained and the counter stopped. With an empty system
  directory the counter continued. The [worker and test](../crates/retroflux-frontend/src/playback/worker/libretro.rs)
  use an empty directory even on fresh launches to avoid saving BIOS states.
  Revisit when persistent states restore the mapping. No firmware files change.

- **`GET_CORE_ASSETS_DIRECTORY`, `GET_PLAYLIST_DIRECTORY`, `GET_FILE_BROWSER_START_DIRECTORY`.**
  RetroArch can return configured paths. We match its unset case only:
  success with a null string in a valid output slot. We reject a missing
  slot rather than dereferencing it. Revisit with explicit directory settings,
  not aliases for firmware or saves. See `runloop.c:2604–2636` and [tests][env].
- **`SET_DISK_CONTROL_EXT_INTERFACE`.** RetroArch pairs path lookup with
  initial-image selection ([drive checks](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L151-L195)).
  Our host can request each optional label or path independently for an
  existing image. The [SDK and exporter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-discs.md) opt into edits with
  `DiscControl::Editable`. The exporter keeps both required callbacks for fixed lists,
  so RetroArch can show Append even when the operation returns false.
  The host accepts nonempty UTF-8 terminated inside a 4,096-byte buffer,
  not arbitrary native path bytes. Unavailable metadata returns `None`;
  we never open it or edit the playlist. The frontend remembers the disc in
  `.retroflux/states/` and offers it before loading (`disk_control_interface.c:680–915`).
  A core that inserts another file under that index goes back to the first disc.
  Revisit before adding playlist editing or native path handling. See [disc tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/disc/tests.rs).
- **Save RAM and RTC.** RetroArch can load partial data or truncate. We
  accept the shorter files it writes for mGBA and Genesis Plus GX, and otherwise
  stop on nonempty size mismatches to protect existing saves; zero-byte
  recovery has separate checks. Clocks are kept per emulator. After a conflict we
  write a recovery file beside the save, and use the temporary folder only if
  that fails (`save.c:401–444`). Revisit only with explicit migration and
  backups. See [source and recovery rules](architecture.md#save-ram) and
  [save tests](../crates/retroflux-runtime/src/save/tests.rs).
- **`SET_SERIALIZATION_QUIRKS`.** RetroArch stores the supplied mask
  (`runloop.c:3029–3036`). Our host returns the supported subset plus
  frontend variable-size support. We remember restrictions even if we don't
  acknowledge them: single-session or unknown flags block disk persistence,
  not play. Revisit with a new quirk or an in-memory-only state API. See
  [negotiation tests][env] and [save format](architecture.md#save-states).
- **`retro_serialize` versus `retro_unserialize`.** RetroArch normally passes
  the exact size. Our SDK export also accepts a larger output buffer and
  writes only the advertised size. Restore requires that size except for
  [older unpadded normal snapshots](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-execution.md). See [ABI and source](clean-room.md#libretro-host-and-sdk-export-cross-check)
  and [export tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/persistence.rs).

## Options, input and presentation

- **MAME 2003-Plus — Skip Disclaimer.** RetroArch uses the advertised default
  absent a saved choice (`core_option_manager.c:1019–1032`). At `d8f78d7`
  (source reference, not a pin for the Android nightly), the core [reads options during load](https://github.com/libretro/mame2003-plus-libretro/blob/d8f78d701e03bb2b9bf04d19557afe12ac916a3e/src/mame2003/mame2003.c#L326-L327)
  and [queues the eight-second overlay](https://github.com/libretro/mame2003-plus-libretro/blob/d8f78d701e03bb2b9bf04d19557afe12ac916a3e/src/usrintrf.c#L2566-L2719)
  before it [accepts states](https://github.com/libretro/mame2003-plus-libretro/blob/d8f78d701e03bb2b9bf04d19557afe12ac916a3e/src/mame2003/mame2003.c#L515-L526).
  The [player and tests](../crates/retroflux-frontend/src/playback/worker/settings.rs)
  default to skipping only the disclaimer on all launches, below saved choices.
  [Warnings are independent](https://github.com/libretro/mame2003-plus-libretro/blob/d8f78d701e03bb2b9bf04d19557afe12ac916a3e/src/mame2003/core_options.c#L134-L162).
  **Observed** in an isolated harness of the upstream option and UI routines
  with a synthetic 60 Hz driver: enabling the option changed the overlay
  from 480 frames to zero; the imperfect-graphics warning still fired.
  Revisit if the core clears the overlay on restore.

- **Core options.** RetroArch [starts at choice zero](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L990-L1030)
  if a modern default doesn't match. We ignore that definition per the ABI.
  We defer core-triggered visibility refreshes until after the run rather
  than reentering the core. Revisit if a core depends on same-call visibility;
  test pending updates and recursion first. See [option tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/options/tests.rs).
- **Identity, language and messages.** RetroArch can return a configured
  username, select a locale and route messages separately to log and OSD
  (`runloop.c:1748–1785,1984–1999`). We return null for `GET_USERNAME`,
  report English, use US option definitions and send even OSD requests to
  the console. Revisit with a locale preference or an overlay that handles
  message lifetimes. See [options](architecture.md#core-options) and [console tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/diagnostics.rs).
- **Controller IDs and ownership.** RetroArch masks subclass bits during
  polling and may retain nested controller pointers. We require base IDs
  for polling, preserve subclasses for selection, and keep exported choices
  alive until replacement or deinit. Revisit with an ABI change or a failing
  core; preserve the [lifetime regression](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/controllers.rs).
  See [header and source](clean-room.md#libretro-host-and-sdk-export-cross-check).
- **`GET_INPUT_MAX_USERS`.** RetroArch returns a configured count
  (`runloop.c:3359–3361`). We ask the active input source and decline if it
  has no limit to report. Revisit when adding user-configurable port limits.
  See [input capability tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/input.rs).
- **`GET_OVERSCAN` and `GET_CAN_DUPE`.** RetroArch consults the crop setting
  and always advertises frame repeats (`runloop.c:1378–1390`). We request
  cropped output and advertise repeats only if the sink supports them.
  Revisit with configurable cropping or a new video sink. See [overscan tests][env]
  and [repeat fixtures](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/lib.rs).
- **`GET_PREFERRED_HW_RENDER`.** RetroArch follows the active driver and
  allows switching by setting (`runloop.c:2226–2272`). On Linux desktop we prefer
  available Vulkan, then GL Core, then the highest verified GLES tag.
  [Handheld GLES](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-gles-plan.md#preferences-in-both-directions) probes
  the share group instead. A forced API reports its type but returns
  false to disallow switching. Revisit with a new backend or driver fallback;
  a core may try a different API anyway. See the [Flycast probe](clean-room.md#linux-hardware-playback).
- **Exported GLES requests.** RetroArch 1.22.2
  [reports a driver, not its build's API](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2226-L2272).
  Its [request checks](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L724-L855)
  allow GLES on fixed `gl` or `glcore` and reject the wrong API before
  commitment. Our [exporter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/ffi/hardware.rs)
  therefore probes GLES after exact desktop matches even for a fixed hint,
  without allowing Vulkan. Revisit if the frontend distinguishes GLES hints.
  On Zero's Mali-G31, the [pbuffer reference](zero-performance.md#reference-setup)
  with Pulse (`oracle,vulkan,gles30`, Vulkan registered first) reported
  `OPENGL` with `driver_switch_enable` both true and false. Both runs
  accepted GLES 3 first, produced 60 hardware frames and identical final RGBA.
- **Hardware images.** RetroArch can sample the core's GL texture or Vulkan
  view. On [Wayland](architecture.md#hardware-transfer-and-effects) we retain
  an unfiltered image on the same device for paused redraws and previews.
  Offscreen GPU transfer uses independent display leases instead. Linux
  desktop GLES reads pixels back; SDL2 handhelds share leased textures.
  Vulkan supports same-family
  8-bit RGBA/BGRA views with identity or swapped red and blue, not arbitrary
  component mappings or cross-family ownership transfers. Revisit for a core
  requiring those features. See the [source comparison and tests](clean-room.md#hardware-frame-transfer-cross-check).
- **AV changes.** RetroArch can reinitialize drivers and probe setup again.
  We accept geometry and AV changes only during `retro_run`, validate against
  the active sink and retain the old mode on rejection. Revisit with a driver
  lifecycle change. See `runloop.c:2637–2734,2934–2972` and [diagnostic tests](../apps/retroflux/tests/diagnostic.rs).

## Observed release differences

- **macOS ARM64 oracle.** RetroArch repeats registrations and setup probes,
  including probes inside AV changes. Retroflux doesn't issue them. A rejected
  load exits 0 there and 1 here. Only the reference `observe-memory` scenario
  requests automatic state saving. Revisit on a release or fixture change;
  keep the [scenario assertions](../tests/compatibility/README.md#assertions-and-allowed-differences)
  authoritative rather than requiring identical callback counts.
- **Desktop controls.** The macOS release defaults to pause on focus loss
  and quit confirmation. Retroflux suspends on focus loss; one Esc returns to
  the library. The release settings leave fast-forward muting off;
  we discard accelerated audio. In source, a paused reset requests eight
  refresh frames and a successful load requests one. Retroflux runs no
  hidden refresh steps. Revisit with shortcut or transport changes.
  [Control notes](clean-room.md#desktop-playback-controls) separate observed
  settings from source-only behavior. See [worker tests](../crates/retroflux-frontend/src/playback/worker/tests.rs).
- **Linux Flycast.** The reference used shared EGL contexts and the core
  called rumble from workers. Our offscreen probe used a separate presenter;
  it did not test the native Wayland path. Worker rumble queues
  the latest motor state and returns false because delivery isn't confirmed.
  Revisit with context sharing or verified physical feedback. See [probe and tests](clean-room.md#linux-hardware-playback).

[env]: https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs
[perf]: https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/perf.rs
