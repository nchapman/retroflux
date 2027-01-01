# Frontend lifecycle verification

P17 covers player exits, idle waits, requested output, disc state and game
preferences. The reference is [RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576).
These are source comparisons and targeted release tests, not paired device runs.

## Closing a game

- [Desktop](../apps/retroflux/src/launcher/host.rs) disconnects native requests
  after the event loop. [SDL2](../apps/retroflux-handheld/src/host.rs) drops the
  launch receiver and pending display first. Both pass the loop result, including
  errors, to `Application::shutdown`. [Miyoo](../apps/retroflux-handheld/src/miyoo/main.rs)
  does the same after `play`, before final video cleanup.
- [Android](../apps/retroflux-android/src/activity.rs) releases graphics and
  the window on `TerminateWindow` without ending play. `Destroy` leaves the
  poll, releases the surface even if termination never arrived, then shuts down
  before another input batch or draw. The [application tests](../crates/retroflux-frontend/src/application/tests.rs)
  exercise graphics reset and shutdown directly from active play with no
  intervening suspend. Reopening the library shows one play and one time credit.
  Other tests cover return to library, failed finish, repeated shutdown and
  keeping both host and finish errors. This simulates application calls, not
  NativeActivity delivery or native handle lifetimes.
- The [worker](../crates/retroflux-frontend/src/playback/worker/libretro.rs)
  closes a started session even on preparation or playback failure. Only clean
  teardown permits final publication. [Headless](../apps/retroflux/src/main.rs)
  closes after inspection and before propagating playback results;
  [option and controller validation](../apps/retroflux/src/options.rs) closes
  on post-start errors. This audit concerns normal and error returns from
  player entry points, not process kill, panic, Lab or smoke-test failures.

## Idle and output

The [SDL session test](../apps/retroflux-handheld/tests/session.rs) loses focus,
finishes a dirty draw and sees a 1,000 ms fallback wait without another redraw.
A pending presentation retry requests 16 ms, then returns to the idle wait.
SDL2 events can interrupt the wait; SDL 1.2 still polls physical input
within 8 ms.

The [application tests](../crates/retroflux-frontend/src/application/tests.rs)
exercise [shared scheduling](architecture.md#application-tasks-and-wakes)
with a one-slot wake channel. A library notification alone doesn't redraw
gameplay, and a playback notification survives a merged wake. A queued
draw suppresses an expired game timer, not controller polling or repeats.
Across all five host layouts, the application discards a finished game's
pending frame and draws the library instead. Losing focus or a surface
can't substitute for the neutral pad sample needed to accept another launch.
These tests don't measure power or exercise physical controllers, displays
or Android lifecycle delivery.

[RetroArch checks active drivers and suspension](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3110-L3147).
The [ABI flags](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L5062-L5099)
request source output, not proof of a live device. Headless counters still
consume pictures and samples; muted playback routes samples to the accepting
[discard sink](../crates/retroflux-frontend/src/playback/worker.rs). The
[environment test](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs)
checks the null probe and exactly video plus audio for unblocked and normal
pacing with and without a target rate. Mute is downstream of this query.

## Discs and identity

The [diagnostic core](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/observe.rs) serializes its selected
image. A [paused worker test](../crates/retroflux-frontend/tests/playback.rs)
selects index 1, saves, selects 0, loads and resets. The old menu reported 0
on load and, once load was fixed, 1 on reset. Both operations now refresh the
snapshot from the core immediately, without resuming. Automatic resume already
restores before the initial snapshot. [Loader tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/disc/tests.rs)
cover both callback tables: even a successful selection that reports another
valid image now triggers a best-effort rollback before closing the tray.

This does **not** persist a separate initial index. A core that omits the drive
from serialized state cannot rely on restoration. RetroArch optionally
[sets an index before content load and verifies it afterwards](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4800-L4819).
That needs [index and path validation](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L7386-L7422),
not an unchecked post-load swap. See the [SDK and exporter limits](compatibility.md#standard-disk-control-for-psx).

[Game preferences](../crates/retroflux-frontend/src/settings/preferences.rs)
now resolve existing content before hashing. Tests cover `..`, Unix symlink
aliases and distinct same-name files. Missing content keeps the absolute key.
If only the old spelling has overrides, opening that spelling reads them and
an explicit save migrates them. Hashes cannot recover other unknown aliases.
This does not change content loading, trusted roots, or [playlist save scope](../crates/retroflux-frontend/src/playback/worker/saves.rs):
identical playlists in different directories can refer to different media.
