# Retroflux Handheld

The shared handheld application has two Linux hosts. `retroflux-handheld`
uses SDL2, Vulkan or OpenGL ES 2, and ALSA; [`retroflux-miyoo`](miyoo-mini.md) uses
SDL 1.2 and software rendering. Both are experimental frontends
for Linux handhelds. They run [the same Rust application](architecture.md#graphical-application)
as desktop and Android. Both load [trusted Libretro cores](#trusted-libretro-core)
from shared libraries; no emulator is linked into either host. Retroflux Boot
is a separate project for launching it, handling updates and recovery.

**Use the build for your device.** The two SDL2 builds link against different
ALSA interfaces. The Mini uses a separate ARM32 binary without ALSA or GLES.

| Device | Build task | Output |
| --- | --- | --- |
| [TrimUI Brick](#build-for-the-trimui-brick) (1024×768) | `mise run handheld:build -- brick` | `target/brick/retroflux-handheld` |
| [AArch64 Linux with versioned ALSA](#build-for-aarch64-linux-with-versioned-alsa) | `mise run handheld:build -- alsa` | `target/alsa/retroflux-handheld` |
| [Miyoo Mini / Plus](miyoo-mini.md) (640×480 or 752×560) | `mise run miyoo:build` | `target/miyoo/retroflux-miyoo` |

Both SDL2 builds accept [direct Linux launches](#launch-directly-on-linux).
The Brick and Mini have [LessUI](https://github.com/LessUI-hq/LessUI) Tool packages.
Local and QEMU tests don't establish compatibility with physical hardware.
For Mini controls and testing, follow the [Miyoo Mini guide](miyoo-mini.md).
The rest of this page describes the SDL2 host.

Both build scripts stage `Cores/retroflux_pulse_libretro.so` beside the
executable. **Copy `Cores/` with the executable**, including on Miyoo. The
one-byte `Pulse.pulse` in the library selects the test pattern; it isn't the core.

## Upgrade an existing card

1. Quit Retroflux and back up the card, including saves. Direct launches,
   LessUI and local runs use the existing spelling of `Roms/` or `ROMs/`.
   **Don't create a second directory.** If both exist, startup stops rather
   than guessing. Compare both backups and prepare a card with a single
   library root, keeping conflicting files separate.
2. Copy loose games into [system folders](library.md#library-layout) under
   that same root. For example, copy `Roms/Pulse.pulse` to
   `Roms/pulse/Pulse.pulse` and Game Boy games to `Roms/gb/`. Don't overwrite
   existing files; use another filename if a local demo was already seeded.
3. Install the new executable **with its separate `Cores/` directory** or
   install the complete LessUI pak. Include [target-specific cores](#trusted-libretro-core)
   for your games. Restart and verify the copies before relying on them.

Retroflux doesn't move or delete your files. Recognized loose games trigger a
startup reminder; press **Back** to continue. Only games in system folders
appear in the library.

## Game transitions

A card launcher can set `RETROFLUX_GAME_TRANSITION` to seed **App Settings →
Display → Game Transition** for the session. Use `reveal` (default), `iris`,
`shutter`, `fade` or `instant` (no launch or quit animation). Unknown values
are ignored. The player can still change the setting. This also applies to
local cards and Pulse probes; it doesn't select a renderer or change theme motion.

## Choose a renderer

The SDL2 executable uses the OS graphics drivers. It doesn't ship a Vulkan
loader or ICD, change graphics settings or identify firmware. Set
`RETROFLUX_RENDERER` in the environment before starting the app:

| Value | Startup order |
| --- | --- |
| unset, `auto` or `vulkan` | Hardware Vulkan, then GLES |
| `gles` | GLES, then hardware Vulkan if GLES setup fails |

These are preferences, not requirements. The library and software games
use the first working presenter. A core can query that preference and
request a different API. The [session driver](../apps/retroflux-handheld/src/drivers.rs)
follows the [RetroArch switching policy](clean-room.md#handheld-driver-selection-and-frame-lifetime):

- GLES requests prefer shared EGL textures even if the library used Vulkan.
  If sharing is unavailable, the host can upload pixels from offscreen GLES.
- Vulkan requests use the negotiated device for game frames and overlays,
  even if the library used GLES. Native Vulkan and shared GLES avoid display readback.
- A rejected request lets the core try another API or provide pixels.
  After unload the worker joins before the host tries the previous library driver first.
  The next launch reports the driver that actually opened, including fallback.

Look for `Retroflux library:` and `Retroflux session:` on stderr. A launcher
can set the variable for a particular platform without changing the core
or requiring a firmware-specific build.

[Vulkan startup](../apps/retroflux-handheld/src/vulkan.rs) skips CPU and
known software drivers. Hardware that reports no Vulkan conformance version
still gets a capability check. The host tries an SDL window first, then
(fullscreen only) an upright, exact-size `VK_KHR_display` mode and plane. The
compositor needs an opaque RGBA8 or BGRA8 unorm FIFO swapchain with copy
support on its own graphics queue. It submits the actual library UI and
checks the present result **before** committing to that renderer. Failed
candidates release their resources before the next attempt.

The handheld keeps cached theme artwork within the GLES atlas limit (512 pixels
per side) across driver switches. Minimized windows suspend presentation.
If Vulkan reports surface loss during acquisition or presentation, the host
retires the swapchain and tries one replacement surface on the same device
and queue. SDL creates it on the event thread, even during a native session.
A successful present resets the retry limit. Device loss or a failed recovery
ends rendering rather than relaunching the core.

| Environment | Evidence |
| --- | --- |
| Linux Wayland, Intel Lunar Lake, Mesa 26.3.3 | 180 Pulse game presentations per probe, both switch directions, pause, unfiltered preview, load and library restore. Not physical scanout verification. |
| Stock Brick | Earlier GE8300 device creation was headless. Presentation and EGL pbuffer compatibility unverified. |

For device verification, start normally with a disposable card, check the
reported renderer, and **look at the panel**. Check library artwork, launch,
video orientation, pause redraw, save preview, load, return to library and exit.
Compare with `RETROFLUX_RENDERER=gles` on the same workload. A successful
queue present alone doesn't prove the panel showed it, or measure latency.

## Try the handheld build on Linux

Install mise, Mesa, and the SDL2 and ALSA development packages. Use a graphical
session with room for a 1024×768 window. On Debian or Ubuntu, the development
packages are `libsdl2-dev`, `libasound2-dev` and `pkg-config`.

```sh
mise run handheld:run
mise run handheld:test
LIBGL_ALWAYS_SOFTWARE=1 mise run handheld:test
# Also, on a machine with hardware Vulkan and a presentable SDL window:
mise run handheld:vulkan
```

`handheld:run` uses the actual [SDL host](../apps/retroflux-handheld/src/host.rs),
not a desktop skin. It creates `target/brick/sd/ROMs/pulse/Pulse.pulse` if absent.
For Game Boy, install `retroflux_gb_libretro.so` in `target/release/Cores/`
and add your own `.gb` or `.gbc` files in `ROMs/gb` or `ROMs/gbc`.
Use a **test copy**: the simulated card, saves and preferences are all under
`target/` and can disappear during cleanup. No touch or mouse input is needed.

| Action | Brick | Local keyboard |
| --- | --- | --- |
| Move / page | D-pad | Arrows |
| Confirm / back | A / B | Z / X |
| X / Y (Game Actions in library) | X / Y | A / S |
| Shoulders | L / R | Q / W |
| Start (App Settings) / Select | Start / Select | Enter / Backspace |
| Pause, go back, exit at library root | Tap Menu | Escape or F1 |
| Close the local host | — | F10 |

Choose **Quit Game** to return to the library. In the [pause menu](ui.md#in-game-options),
Left/Right selects a state slot on the save/load rows. Battery RAM and RTC are
separate from manual snapshots. [Play and Start Fresh](library.md#launch-games)
use the same automatic resume rules as desktop. The host pauses on SDL focus loss and clears
held inputs. It doesn't implement hardware suspend or change CPU, speaker or
backlight settings. Menu + volume is reserved for LessUI brightness control.

`handheld:run` and `handheld:test` set `MESA_GLES_VERSION_OVERRIDE=2.0`. Check the reported GL version
and renderer; a non-Mesa driver may ignore the override. `handheld:test` compares a
shared menu against a non-sRGB wgpu RGBA8 target (one 8-bit level of blend
rounding allowed), checks
video orientation, retained redraws and notifications, then runs 180 Pulse publications
with a temporary library, pause, save preview and load. The [scaling test](../apps/retroflux-handheld/src/display/scaling.rs)
runs once on GLES 2 and again with the Mesa override set to 3.0 for the
coordinate cache. It checks the actual context version, compares every RGB
pixel against an integer reference across five output sizes and all four
turns, and exercises retained redraws, source changes and scrolling stripes.
Exact enlargements must match byte for byte. Other draws allow two levels
for sampler rounding. A separate test simulates a GLES 2 driver without
fragment high precision and checks the nearest fallback. The probe opens the default
audio device and may play a quiet tone. Check the audio counters: muted fallback
is not proof of audio output. SDL owns the window even when the Vulkan worker presents.
`handheld:vulkan` checks the GPU image copied to the swapchain against
the same orientation, overlay and retained-frame assertions.
It also stages isolated GLES-only, Vulkan-only, dual-API and software Pulse
builds, verifies both switch directions, tests fallback without an ICD and
requires the original library renderer after unload. The GLES renderer blends
in display-encoded space, so translucent pixels and text edges can differ from
a desktop surface that uses linear blending with sRGB conversion.

### Time a game launch

Run `RETROFLUX_LAUNCH_LOG=1 mise run handheld:run` or set the same variable in
the device launcher. Lines starting with `Launch` on stderr share one monotonic
clock in milliseconds across threads and launches. Subtract **library confirm**
from **first swap returned** for the time from selection through the first
buffer swap, not the panel's scanout time. Compare adjacent milestones to
isolate loading, audio open, frame production and rendering. Audio also opens
on resume. Capture stderr in RAM on the handheld to avoid timing SD writes.

### Isolate audio startup

`mise run handheld:audio` uses the [cross-build prerequisites](#build-for-the-trimui-brick)
to build only the [silent comparison](../crates/retroflux-audio/examples/handheld-audio.rs).
Copy `target/brick/handheld-audio` to a temporary directory on the Brick and run
`./handheld-audio` over SSH. It uses the default audio output without starting the
frontend, touching game data or changing the mixer. No button presses required.

On Linux, Retroflux tries 48 kHz stereo float on the default ALSA output
before asking CPAL to enumerate configurations. If the stream fails to open
or start, it falls back to normal negotiation. Explicit device selections and
other audio backends always use the device's default configuration.

The test opens 48 kHz stereo float streams directly and via CPAL's default
configuration lookup, checking that the two configurations match. Each run
waits for a silent callback. Compare **select** and **total** (through play)
with the separate Retroflux open and capability enumeration timings. Run it
under the same launcher conditions when comparing results: a menu holding
the audio device open can affect timings.

## Launch directly on Linux

A Linux launcher can start `retroflux-handheld --device` fullscreen without
LessUI. Set `RETROFLUX_STORAGE` to the absolute path of the card or isolated
trial root, not `ROMs` itself. The built-in Brick profile needs just
`RETROFLUX_DEVICE=brick`. For other devices the trusted launcher supplies
an opaque `RETROFLUX_DEVICE` ID and a matching `RETROFLUX_PROFILE` JSON
string. For example:

```json
{"v":1,"device":"example","size":[800,600],"userdata":"test-card",
 "pad":{"name":"Example pad","buttons":["Menu","R2","A","B","X","Y",null,"L2","VolumeUp","VolumeDown"],"axes":2,"hats":2,"dpad":1}}
```

Boot owns the real profiles. The SDL host validates the version, ID, panel
width and height (1–8192 each), and preferences namespace (1–64 ASCII
letters, digits, underscores or hyphens). Use at most 4096 bytes. The
joystick name and button, axis and hat counts must match exactly, including
after reconnect. `dpad` selects a zero-based SDL hat. Each entry in `buttons`
maps that raw SDL index to a unique action or `null` for unused. Supply
A, B and Menu; optionally X, Y, Start, Select, L, R, L2, R2, L3, R3,
VolumeDown and VolumeUp. This profile supports digital triggers, not axis
bindings. Neither the model ID nor the profile grants device access.

Like `--lessui`, this mode requires a controller and an existing library.
It never adds Pulse.
Paths relative to the card root are:

- `ROMs/` — [system directories](library.md#library-layout), with favorites and play statistics in sibling `ES-DE/` data.
- `Saves/Retroflux/` — [battery saves](library.md#find-and-move-saves) in
  `Saves/`, states in `States/` and session settings in `.retroflux/`.
- `.userdata/<userdata>/Retroflux/` (`tg5040` on Brick) — navigation history,
  UI size and theme settings.

Install trusted [themes](emulationstation-themes.md#using-a-theme) in `Theme/`
(default) or `Themes/<name>/` under that device's Retroflux data directory
(`$USERDATA_PATH/Retroflux` on LessUI). Press **Start** → **Theme** to switch.
The SDL2 build supports [navigation sounds](emulationstation-themes.md#motion-and-sound);
the Miyoo build doesn't open a menu audio device.

Only interactive `--device` reads `RETROFLUX_READY`. If the launcher needs a readiness
signal, it can supply an absolute file path in a private temporary directory.
The host writes `ready\n` once after the first successful buffer swap returns,
not when the window opens. Invalid paths and write failures are reported on
stderr without ending the session. Otherwise leave the variable unset.

### Read the supervisor battery

Only `--device` (including fullscreen probes) reads `RETROFLUX_SESSION_FD`.
A trusted supervisor may pass exclusive ownership of one connected Unix stream
socketpair endpoint across exec. Supply its decimal descriptor number (above 2)
with close-on-exec clear. The client validates it and sets close-on-exec before
SDL starts. Leave it unset for normal Linux battery discovery in interactive
sessions. An invalid grant disables the indicator instead of reading local power
supply files.

For interactive sessions with verified model and firmware labels, the
supervisor can also grant a separate read-only `RETROFLUX_BATTERY_FD`
using the same descriptor rules. Send an initial v1 battery reply (below)
and then only changed readings, with no client requests. The shared RxRust
monitor wakes the UI for distinct values and retains only the latest one
for the library or Pause. A null reading hides the indicator until recovery.
Invalid framing, malformed data or EOF clears it and ends only this feed.
The feed is independent of control requests and power transitions.

Without the feed the library and Pause battery worker sends `{"v":1,"get":"battery"}`
followed by LF. The [v1 fixture](../apps/retroflux-handheld/tests/fixtures/battery-v1.jsonl)
shows the request and both possible responses. A reply must fit in 256 bytes
including LF. `battery` is either null (unavailable) or an object with integer
`percent` (0–100) and boolean `charging`. Additional fields are ignored. A null
sample clears the indicator but permits another poll. Invalid data, disconnect
or a 500 ms exchange timeout clears it and retires the stream. For verification,
set `RETROFLUX_LAUNCH_LOG=1` to log received percent and charging on stderr.

This is a host protocol, not a libretro requirement. [RetroArch v1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_powerstate.c#L33-L94)
queues frontend power queries and stores the latest result globally. Retroflux
keeps the reader and result in the application's own asynchronous monitor.

### Adjust session brightness

With a valid session stream, an interactive `--device` supervisor can grant
`RETROFLUX_SESSION_BRIGHTNESS=1` (library only) or `live` (also during
play and Pause). From the library press **Start → L** to
wrap to **Device**. Entering or returning to this page refreshes granted
brightness and speaker levels unless a request is still pending.
Left and Right change Brightness one step at a time.
The value is a confirmed level / maximum, not a percentage. The number
and arrows stay in place while waiting for a reply. Steps don't queue. If unavailable, **A** requests a fresh reading, never a replay
of the write. There is no reset or saved brightness preference. Without
the grant, including in probes, Handheld doesn't install this control.

The [brightness fixture](../apps/retroflux-handheld/tests/fixtures/brightness-v1.jsonl)
alternates requests and responses. The host serializes battery and brightness
exchanges off the UI thread. Brightness IDs start at 1; read before setting
an absolute level. The supervisor owns calibration, limits and restoration.
Null clears the value; wrong IDs, inconsistent readback, invalid levels and
transport failures retire the shared connection. Launch logging includes
received levels.

[RetroArch v1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/menu_setting.c#L13789-L13805)
also gates brightness on frontend support. Its
[driver dispatch](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/frontend/frontend_driver.c#L530-L543)
is a frontend choice, not a core or libretro API. The shared Retroflux
frontend uses an optional asynchronous provider. Desktop, Android and Miyoo
don't supply one; the SDK, cores and rendering paths are unchanged.

### Adjust speaker volume without changing mute

The independent `RETROFLUX_SESSION_SPEAKER_VOLUME` grant adds **Speaker
volume** to the library's Device tab, below Brightness when both are present.
Use `1` for library only. Only a supervisor that verifies the active game
audio route may send `live` to also support in-game volume keys.
With `live`, the Device tab and the library, game and pause indicators show
the confirmed speaker level rounded to the nearest whole percent. For a
0–30 range, steps 1, 2, 15 and 30 show **3%**, **7%**, **50%** and **100%**.
The library-only grant keeps diagnostic units such as **5 / 6**.

This is an output level, not the game's Sound preference. The supervisor
reports mute separately: **50% (muted)** means the level is halfway up but
there is no speaker output. Left and Right never request an unmute. A failed
exchange doesn't imply zero or mute. The same pending and retry rules as
brightness apply. Neither control requires the other.

The [volume transcript](../apps/retroflux-handheld/tests/fixtures/volume-v1.jsonl)
uses a separate sequence starting at 1 on the same stream. Both directions
identify the speaker; mismatched output, missing mute flags and stale replies
retire the stream. Probes don't install either control. As in
[RetroArch v1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L449-L464),
gain and mute are distinct frontend concerns. Here the supervisor owns the
hardware mixer; there is no change to core audio or SDK sample processing.

### Read device information

In a supervised library, **Start → L → Device** can also show four read-only
rows: **Battery**, **Model**, **Firmware** and **Library renderer**. Battery
shares the header's sample. An unknown reading is **Unavailable**, not 0%.
The renderer is the one the library opened after any fallback, not a
preference or a claim about a game's renderer.

The supervisor supplies `RETROFLUX_SESSION_MODEL` and
`RETROFLUX_SESSION_FIRMWARE` together with a valid session descriptor.
Each label must be printable ASCII, 1–48 bytes, with non-space text.
Missing or invalid labels omit the information rows without affecting
controls. These labels never select drivers or enable writes.

Like [RetroArch v1.22.2's system information](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/menu_displaylist.c#L2088-L2213),
these are frontend facts, not a libretro or SDK extension. Other interactive
hosts don't currently supply this optional information.

### Use supervised shortcuts

With mapped volume buttons and at least one level grant,
tap **Volume −/+** for speaker volume
or hold **Menu** and tap **Volume −/+** for brightness. Release either key
first. Menu alone acts on release. A chord never opens the menu or falls
back to the other control if its provider is absent. Pressing both volume
directions together cancels the adjustment.

Each release requests at most one step. The temporary indicator uses the
same readback as **Device** and doesn't move focus. Wait for confirmation
before stepping again. An unavailable control retries the read, not the
write. With the explicit `live` grant, **Volume −/+** also works in a game
and on pause. `RETROFLUX_SESSION_BRIGHTNESS=live` independently enables
**Menu + Volume −/+** in play and Pause, even before the first game frame.
No speaker grant is needed. The game overlay returns
to the previous status after 1.5 s; a reset confirmation takes priority.
Stock launches keep their existing input handling.

The SDL host supplies edges, not actions for cores. The shared frontend
excludes simultaneous directions like [RetroArch v1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6373-L6403),
but doesn't accelerate holds. Desktop and Android don't supply this grant.

### Exercise power coordination without suspending

A supervised interactive `--device` trial can supply a second inherited
Unix stream, `RETROFLUX_POWER_FD`. It is independent of status queries.
The [one-shot v1 transcript](../apps/retroflux-handheld/tests/fixtures/power-trial-v1.jsonl)
starts with the client. The supervisor selects a simulated tap, idle interval
or hold. Idle resets on input. Hold requests normal exit and game teardown;
it never powers off the device. No stream means no listener or timer.

Preparation blocks new input and presentation, clears held actions and
opens Pause if needed. The playback worker closes its stream and checkpoints
supported RAM and RTC after earlier commands. Publication warnings, worker
loss and timeouts are failures, not permission to sleep. Launch transitions,
pending library or level operations and themes without verified audio
teardown can veto preparation. A mock wake or cancellation leaves a prepared
game paused until explicit resume. The display must be available and controls
released before input is accepted. This is not a real kernel suspend test.

The [button trial](../apps/retroflux-handheld/tests/fixtures/power-button-v1.jsonl)
negotiates `watch` instead of a timer. The supervisor owns Power input,
backlight recovery and the grace period. On `doze` the shared
frontend opens Pause and checkpoints with the stream still available for
quick resume. Only `quiet` permits `prepare` to close audio and checkpoint
again. A second tap can skip that stage. Only a confirmed user `wake`
after the current checkpoint and neutral input can resume previously
running play. A manual pause survives. Timeout, failure or cancellation
never grants automatic resume. The supervisor can also disarm an unused
watch with `done`. This protocol grants no kernel power authority.

For [interactive trials](../apps/retroflux-handheld/tests/fixtures/power-live-v1.jsonl),
`watch-live` keeps the same session across Power cycles. After the second
checkpoint, stay paused until another tap, not a timer. A heartbeat while
playing or waiting for wake requires an SDL thread acknowledgement. After
restore the client sends `listening` with the next ticket only when input
is ready. This is backlight-off standby, **not kernel suspend**.

### Standalone low battery warnings

The supervisor can include a warning on an awake heartbeat, for example
`{"v":1,"op":"heartbeat","id":1,"low_battery":5,"shutdown_pending":true}`.
`low_battery` is an integer from 0 through 100. `shutdown_pending` is an
optional boolean that defaults to false. The supervisor can request either
warning at any percentage. Missing or invalid warning data leaves the heartbeat
and its ticket unchanged. The SDL thread acknowledges before drawing. Bare
heartbeats neither dismiss nor extend a warning.

For about four seconds, the warning shows the percentage and asks you to
plug in. It appears in the library, in play or over Pause, including a paused boot.
**Plug in now to avoid shutdown** means the supervisor may soon send `close`.
Only the supervisor samples for warnings, issues reminders and decides to
close. The warning itself never resumes a game or prevents standby.

### Standalone Power shutdown and paused boot

In standalone mode, waking the handheld never resumes play. A second
tap during the grace period and a wake after suspend both
return to **Pause**. Choose **Resume** to continue. If Pause was already
open, it stays on the same page. Sleeping in the library returns to the
library. During the grace period the retained audio stream stays silent;
after deep sleep the closed stream waits for Resume before reopening.

At durable sleep entry the handheld draws Pause behind the dark backlight
while input and gameplay remain blocked. It waits for a new native redraw
(or a successful synchronous draw) before allowing deep sleep. This keeps
the last running frame off the panel on wake. The host checks for released
controls at 16 ms intervals during restore, not throughout standby. The RAM
log times Pause presentation and the wait from restore to input readiness
separately; neither measures physical panel latency.

In a supervised standalone session, `watch-live` can request a durable
checkpoint with `{"v":1,"op":"doze","id":1,"disk":true}`. Only a successful
`quiet` reply adds `sleep_resume`: `library` when no game is open, otherwise
`pause-v1:` followed by the 64 lowercase hex digits of the same selection
as a clean shutdown (no newline in JSON). Other sessions, one-shot trials
and requests without the boolean `true` retain the ordinary protocol.

Before `quiet`, even for a quick wake, the paused worker finishes the RAM
and RTC checkpoint and writes the automatic state against those files without
running another frame. A later `prepare` closes audio without changing that
battery image. Manual slots and the exit receipt are separate. Missing game
identity, unsupported paused restore, save warnings, write failures and timeouts
do not authorize a hint. The supervisor alone verifies the card, publishes
and syncs the hint before suspend, and retires it before input on wake or
cancellation. The player does not write `resume.next` on standby.

In standalone `watch-live`, the supervisor may also close during deep
standby, but only if `disk:true` produced `quiet` with `sleep_resume`.
Answer `prepared` (or `listening` after a heartbeat in that standby) with
`{"v":1,"op":"close","id":1}` using the current ticket. The player stays
inhibited and shuts down normally without waking. For a game, the clean
`resume.next` must match `sleep_resume` plus a newline; `library` still
produces no file. A warm, busy or failed checkpoint never permits this close.

This is frontend policy, not a libretro sleep operation. [RetroArch v1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4360-L4368)
selects automatic loading at startup according to settings and entry slot.
Here the supervisor hint selects a game and only a verified pre-frame restore
can open Pause. Host tests exercise Pulse, not physical suspend or power loss.

In `watch-live`, holding Power while awake can answer the current
`listening` ticket with `{"v":1,"op":"close","id":1}` (use the current ID).
The supervisor sends close at the hold threshold without waiting for
release. This ends the stream without a doze or a wake. SDL Quit and this close both
join playback and finish saves before the host exits. Only the supervisor
controls power. A disconnect or wrong ticket is an error, not a close.

For the supervised `--device` single-Pulse trial only, the boot shell sets
`RETROFLUX_STANDALONE=1` with a private absolute `TMPDIR`. It consumes its
persistent hint into `TMPDIR/resume` before startup and persists a nonempty
`TMPDIR/resume.next` only after clean exit. Pass the bytes unchanged, including
the newline. The player consumes at most 1024 bytes of marker data; the
versioned digest identifies the selected library path but cannot specify one.
A clean game shutdown publishes a replacement only after the automatic state
commits. Shutting down again at boot Pause reuses the validated state. A
library exit, including after choosing Quit in Pause, produces no marker.

The normal resolver and state checks still apply. A mismatch, missing or
stale state, or a refused load returns to the library without starting play
or replacing the save. Only Pulse is verified for state loading before the
first step. Ordinary manual launches retain their usual warm-up. On a match,
look for `Standalone: Pause ready` after a successful redraw and neutral
controls. The live Pause menu has no game backdrop yet. With
`RETROFLUX_LAUNCH_LOG=1`, `cold resume paused` must precede any `opening audio`
or `first frame published`, neither of which should appear until Resume.

### Probe a fullscreen device without a library

Run the device build with its bundled `Cores/` beside it. Turn down the volume
first. Set the same device ID and profile as for a
[direct launch](#launch-directly-on-linux), then run
`./retroflux-handheld --device --probe`. The probe uses the same
fullscreen presenter as interactive `--device`, but creates a temporary card
with a one-byte Pulse cartridge. It ignores `RETROFLUX_STORAGE` and
`RETROFLUX_READY`, needs no controller and removes the card on normal exit.
Look for 180 game presentations, library driver restoration and a successful
pause, save preview and load check.

`--device --probe-software` expects software frames; use a software-only Pulse
build for that check. `--device --probe-offscreen` expects GLES readback;
set `RETROFLUX_RENDERER=gles` with a GLES-capable Pulse build. These flags
check the transport, not just whether a picture appeared. Without `--device`
all three probes use a windowed Brick profile. `--smoke` stays headless.

As in [RetroArch 1.22.2's SDL2 driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/sdl2_gfx.c#L353-L362),
fullscreen is a host window choice, not a libretro requirement.

## Trusted Libretro core

Both hosts use the [system and extension registry](../crates/retroflux-frontend/src/emulators/bundled.rs)
to choose a fixed filename in `Cores/` beside the running executable, **not**
in the working directory or library. Install regular files, not symlinks. A
recognized game may appear before its core is installed; launching it reports
the missing file. No core is downloaded or discovered by scanning `ROMs/`.

Pulse is built separately and staged automatically. To add compatible cores
to a device build or LessUI package, set `RETROFLUX_HANDHELD_CORES` to a trusted
directory of libraries cross-compiled for **that target** (AArch64 for the SDL2
host, ARMv7 hard-float for Miyoo). For example:

```sh
RETROFLUX_HANDHELD_CORES=/path/to/brick-cores mise run handheld:package
RETROFLUX_HANDHELD_CORES=/path/to/mini-cores mise run miyoo:package
```

Use `retroflux_<id>_libretro.so` with `gb`, `gba`, `nes`, `snes`,
`md` (formerly `genesis`), `p8` (formerly `pico`) or `psx` for `<id>`. Only these filenames are copied from the supplied directory;
Pulse always comes from this build. Use matching system folders such as
`ROMs/nes`, `ROMs/gba`, `ROMs/snes`, `ROMs/megadrive`, `ROMs/pico8` and `ROMs/psx`.
This naming convention doesn't guarantee performance or compatibility.

Supply the desired cores on **every** device build or package run. Both
refuse unexpected entries in the output `Cores/`, including previously staged
cores no longer requested, hidden files and links. They don't clean it for
you. Back up the affected build output and set the staged `Cores/` or pak
aside before retrying. Keep the source libraries outside the staging area.

On SDL2 only, to map additional system and extension pairs,
specify one trusted shared library outside `ROMs` and a comma-separated list
of content extensions, without dots. For example, with your own compatible
AArch64 Linux GLES 2 build of Flycast, edit the last line of **your local
copy** of `launch.sh` (the working directory is the pak):

```sh
exec ./retroflux-handheld --lessui --trusted-core ./flycast_libretro.so gdi,cdi,chd
```

For a local build, append the same arguments after `--local target/brick/sd`
using a library built for the development host. Only select extensions the
core advertises. A registered system and extension pair still selects its
installed core. For example, this maps Dreamcast CHDs but not PSX CHDs.

**This executes native code without a sandbox.** Trust the path, library,
dependencies and content. The library must follow the Libretro ABI, support
coexistence with other loaded cores and repeated initialization on successive
worker threads, and stop all activity at deinit. Keep files in place until exit.
No firmware or game is bundled. The example is not a claim that a particular Flycast build works
on the Brick. Test first with disposable data.

- Under the Retroflux saves directory (`$SAVES_PATH/Retroflux` on LessUI),
  system files use `Libretro/system` and core-managed saves use
  `Saves/<system>`. These are separate from LessUI's
  emulator directories. The frontend also persists Save RAM and RTC when
  exposed by the core. Verify saves and state support with a test copy first.
- On SDL2, hardware cores can request GLES or Vulkan, not desktop GL. The GLES
  baseline is ES 2.0. The worker also accepts ES 3.0–3.2 when the driver can
  create the requested context. The driver must support EGL 1.4, a pbuffer
  and, for combined depth/stencil requests, `GL_OES_packed_depth_stencil`
  on ES 2. With the GLES presenter the worker copies the active framebuffer
  rectangle to a shared texture on the GPU.
  Both contexts wait for GPU completion before handing off or recycling the
  texture. This shared path never reads back game frames for display.
- The SDL2 package's Pulse export offers both APIs and a pixel fallback.
  `--probe` requires native Vulkan or shared GLES through pause.
  `--probe-software` requires pixels on the selected library presenter.
  `--probe-offscreen` simulates missing EGL sharing with a GLES core and
  checks that the host uploads the rendered pixels.
  Headless `--smoke` checks software uploads. All four verify that the
  saved preview contains the original game image without the pause menu.
  Reading the retained texture for a manual save isn't a per-frame display
  transfer.
- `mise run handheld:test` builds the GLES Pulse export and the repository's
  diagnostic core. It checks
  GLES negotiation, callback resolution, depth/stencil, controller setup,
  orientation, repeated frames, the pause overlay, teardown and relaunch.
  Only tests read back the window to verify pixels. Neither those checks nor
  QEMU measure PowerVR performance or establish Dreamcast compatibility.

## Build for the TrimUI Brick

On x86-64 Linux use Docker, rustup, `pkg-config` and, for smoke, `qemu-aarch64`
(e.g. `qemu-user`). From this checkout:

```sh
mise exec -- rustup target add aarch64-unknown-linux-gnu
mise run handheld:check
mise run handheld:build -- brick
mise run handheld:smoke
mise run handheld:package
```

The [build script](../tools/handheld-build.sh) extracts a digest-pinned LessUI
`union-tg5040-toolchain` image into `target/brick/` (about 2 GiB for the SDK).
It doesn't run the container or require a LessUI checkout. Rust's bundled LLD
handles modern object metadata; the SDK supplies GCC, startup files, sysroot,
SDL2 and ALSA. The stripped executable is `target/brick/retroflux-handheld`.

`handheld:smoke` runs that executable on a QEMU Cortex-A53 against the SDK loader
and libraries, without graphics or a sound device. An ALSA warning is expected.
It checks SDL event delivery, library launch, nonblank Pulse frames and a state
round trip in temporary storage. It does **not** emulate the display, drivers,
physical buttons, SD filesystem or device timing.

These are private builds. The host embeds [Geist](../crates/retroflux-ui/fonts/Geist-OFL.txt).
Review licensing, notices and corresponding source obligations for the host
and each included core before distribution.

`handheld:package` refuses to update a staging pak with extra files, including
an older binary under its previous name or a locally added core. Move it aside and rerun
`handheld:package` to create a clean copy. Keep customized launchers outside the
staging directory; packaging replaces `launch.sh`, the binary and requested cores.

## Build for AArch64 Linux with versioned ALSA

Use the same SDK prerequisites as above, plus Bubblewrap, QEMU, `timeout`
and `readelf`. This build and its audio check are opt-in, not part of
`check` or `handheld:test`, because they require a trusted target runtime.
Copy these **AArch64 files** from that runtime, following symlinks, into
`target/alsa/runtime/` under the names shown:

```text
ld-linux-aarch64.so.1  libasound.so.2  libc.so.6  libdl.so.2
libgcc_s.so.1          libm.so.6       libpthread.so.0
```

Run `mise run handheld:build -- alsa`. To reuse an existing runtime without
copying it, supply its absolute directory path instead:

```sh
RETROFLUX_ALSA_RUNTIME=/path/to/runtime mise run handheld:build -- alsa
```

Deploy only `target/alsa/retroflux-handheld` and its sibling `Cores/`.
Keep the runtime files local, out of Git and off the card.

The Brick SDK's unversioned imports can bind to legacy ALSA functions with
different calling conventions. This build links against the target's versioned
`libasound.so.2` and verifies the channel query ABI. It then runs `--smoke`
in Bubblewrap with the target loader and runtime, SDK SDL2 and an integer-only
ALSA null output. This exercises format negotiation without opening a real
device. It cannot verify speaker routing or volume controls.

## Check the Brick LessUI package on hardware

1. Back up the SD card. Copy **only** `target/brick/Tools/tg5040/Retroflux.pak`
   to `Tools/tg5040/Retroflux.pak` on a LessUI card. It contains `launch.sh`,
   `retroflux-handheld` and `Cores/`. No firmware, SDK libraries, games or saves are bundled.
2. For a no-ROM test, copy the one-byte `Pulse.pulse` created by `handheld:run`
   into `ROMs/pulse/` on the card. The device build never seeds the library. Open
   **Tools → Retroflux** on a Brick (`LESSUI_DEVICE=brick`, not Smart Pro).
3. Confirm that the whole library is visible and upright. Check D-pad, face
   buttons, shoulders, triggers, Menu and Menu + volume. Play Pulse for at
   least a minute; check motion and audio, pause, change scale, save and load.
4. With the GB core installed, try a known-good Game Boy cartridge. Quit, relaunch and check the preview,
   state and battery save. Tap Menu at the library root to return to LessUI.
   Check `$LOGS_PATH/Retroflux.log` for loader or driver errors, controller
   counts, frame rates and audio underruns. Verify sleep/wake separately on
   hardware; don't rely on it to preserve unsaved progress.
5. Remove the pak to uninstall. The library is `$SDCARD_PATH/ROMs`; battery,
   states and session settings use `$SAVES_PATH/Retroflux`. Navigation and UI
   size use `$USERDATA_PATH/Retroflux`. Keep `$SDCARD_PATH/ES-DE` for favorites
   and play statistics. Keep those directories if you
   want to retain your data. Existing LessUI save files aren't imported.
