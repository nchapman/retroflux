# Retroflux Handheld on the Miyoo Mini

`retroflux-miyoo` is an experimental ARMv7 hard-float build for LessUI on the
Miyoo Mini and Mini Plus, with a development mode for Onion on the Mini Plus. It runs the [shared handheld application](handheld.md)
with separate software libretro cores, without SDL2, GLES or CPAL. Previous
Onion builds ran on a physical Mini Plus; the new core loading path needs
device testing.

## Play locally

On Linux install mise, a C compiler and SDL **1.2** headers and libraries
(`libsdl1.2-dev` or a compatible SDL 1.2 development package). Use a graphical
session for the windowed app.

```sh
mise run miyoo:run
mise run miyoo:run -- --high-resolution
```

These run the Mini host at 640×480 and 752×560 respectively. The local card
is `target/miyoo/sd`; the host seeds `ROMs/pulse/Pulse.pulse` if absent. Put test
copies of `.gb` or `.gbc` files, optionally [compressed](architecture.md#content), in `ROMs/gb` or `ROMs/gbc` and a
trusted host build of `retroflux_gb_libretro.so` in `target/release/Cores/`.
The local task builds and stages Pulse for you. Put optional
[ES-DE data](library.md#library-layout) beside `ROMs`. Local saves are in
`Saves/Retroflux` and preferences in `.userdata/miyoomini/Retroflux` under
the same root. **Cleaning target removes this card.**

| Button | Linux keyboard |
| --- | --- |
| D-pad | Arrow keys |
| A / B | Space / left Ctrl |
| X / Y | Left Shift / left Alt |
| L1 / R1 | E / T |
| L2 / R2 | Tab / Backspace |
| Start / Select | Enter / right Ctrl |
| Menu (pause, back, exit at library root) | Tap Escape |
| Close window | F10 |

The default **Fit** mode uses the core's intended aspect. The Mini uses the
[shared scaling controls](frontend-scaling.md). Fractional enlargement blends
pixel boundaries by area in RGB565. Exact multiples stay sharp; reductions
still sample the nearest pixel center on the reduced axis.

These are the Mini's keyboard events, not the Brick joystick mappings. On
the original Mini, LessUI uses Start or Select with shoulders to adjust
brightness or volume. On Plus, Menu + volume controls brightness. Retroflux
doesn't change the mixer, backlight, CPU governor or power state.

## Test before deployment

```sh
mise run miyoo:test
mise exec -- rustup target add armv7-unknown-linux-gnueabihf
mise run miyoo:build
mise run miyoo:smoke
mise run miyoo:parity
```

- **test** runs native checks including padded RGB565 surfaces, controls,
  custom audio and both display modes with SDL dummy drivers. It needs
  neither an ARM SDK nor a physical sound device.
- **build** on x86-64 Linux needs Docker for the first SDK extraction, Clang,
  LLD and llvm-ar. The [build script](../tools/miyoo-build.sh) extracts the
  digest-pinned LessUI SDK without starting the image or mounting the checkout.
  Its GCC runs on AArch64, so host Clang uses the SDK's ARM32 headers, startup
  files and libraries instead. Output: `target/miyoo/retroflux-miyoo`.
- **smoke** additionally needs `qemu-arm` (e.g. qemu-user). It stages the pak
  and runs that binary with a Cortex-A7 CPU, the SDK's loader and eager symbol
  binding. At each resolution the [diagnostic](../apps/retroflux-handheld/src/miyoo/smoke.rs)
  injects SDL key events into a temporary library, launches Pulse, checks
  the moving bar and nonzero S16 stereo callback, pauses, saves, verifies
  a preview, loads and returns to the library. No existing card is used.
- **parity** requires a wgpu adapter for a separate UI comparison against
  non-sRGB GPU output, allowing RGB565 rounding. It also runs **smoke** and
  compares native and ARM **active RGB565 row bytes** exactly for a fixed
  library, color pattern, pause overlay and a 160×144 test pattern scaled
  to fit each panel. For that comparison without
  wgpu use `sh tools/miyoo-build.sh smoke --compare`. Live game timing and
  system battery readings aren't deterministic screenshot fixtures.

For a native CPU benchmark, run `mise run video:bench`. It times conversion,
frame handoff and Fit scaling for 160×144 RGB565 input at both resolutions,
not emulation or SDL display flips.

Measure direct RGB565 and converted SDL scanout separately. Direct surfaces pay for
fractional blending without saving a conversion pass. In a Cortex-A53
RAM test, 160×144 Fit to 640×480 took 0.64 ms instead of 0.43 ms with
nearest; including 180° rotation and expansion, streaming took
1.44 ms instead of 2.14 ms. The most expensive direct case tested was
640×480 Fit to 752×560 (5.43 ms vs 2.24 ms). These are medians of six
180-frame means including handoff, **not Mini timings**. Check that case
on a 560p device along with frame intervals and audio underruns.

## Test on Onion (Mini Plus only)

From an Onion App launcher, run `exec ./retroflux-miyoo --onion "$PWD/card"`
with the working directory set to the app's own directory. Use a dedicated
`card` subdirectory: this mode seeds Pulse and uses the local layout above,
not Onion's shared ROM and save directories. It expects `DEVICE_ID=354`
from Onion. Leave the system launcher and boot files in place. Don't run a
second framebuffer owner alongside MainUI.

`--smoke-onion` runs the temporary-library diagnostic with Plus controls.
With SDL's dummy video driver it also checks the rotated 32-bit output,
then verifies that a retained redraw repaints SDL without writing to the
logical RGB565 buffer.

### Native scanout trial

Set `RETROFLUX_MIYOO_VIDEO=gfx` for `--onion` or `--bench-onion` to try
MI_GFX. Unset it or use `sdl` for the default. Smoke, LessUI and local
modes always use SDL. This is for a 640×480 Mini Plus only. Test from the
Onion launcher, not at boot. Before the first pan, the native backend
checks the mode and compares a hidden page containing all RGB565 values
against the software rotation and expansion. Errors stop the run rather
than silently benchmarking SDL. Check that the original virtual geometry
and offset return after exit; forced termination bypasses cleanup. If the
final DMA drain fails, the host deliberately skips mode restoration and
keeps display resources until process exit rather than freeing live buffers.

The renderer draws directly into a cached RGB565 DMA buffer, flushes it
and waits for MI_GFX to rotate and expand into a hidden page. Only the
completed page number and timings go to the [pan worker](../apps/retroflux-handheld/src/miyoo/gfx.rs).
Like Onion RetroArch `f9e959f7`, this lets the next blit overlap a blocking
pan. While a pan is in flight, both its target and the preceding page are
reserved. The renderer can withdraw an unclaimed flip and reuse the third
page. Shutdown joins the worker before restoring the display mode.
The [ABI adapter](../apps/retroflux-handheld/src/miyoo/gfx.c) loads the
device libraries at runtime. SDL still handles input and audio. This does
not change emulation pacing or guarantee VSync.

### Repeat a cold-start benchmark

Run `./retroflux-miyoo --bench-onion "$rom"` from the same Onion App
context, using an authorized `.gb`, `.gbc` or `.pulse` file. The host copies
only that file into a temporary card, opens its system and confirms the game,
runs the normal display and audio loop for 20 seconds without game input,
then closes the session and removes the card. A key press interrupts the
trial. Keep the source file and temporary storage separate from user saves.

Completed SDL trials print `Video` timings to stderr in microseconds (median,
p95 and p99). For plain gameplay, `draw` includes locking the display,
scaling, rotating and expanding to XRGB8888 in one pass. With overlays or
captures, `draw` renders the logical RGB565 frame and `convert` includes the
separate lock, rotation and expansion. Compare `draw` + `convert` across
paths and with older builds. `flip` measures the SDL call. `total` covers
all three. `interval` is the elapsed time between consecutive flip returns, not the panel refresh period.
The first presentation establishes the baseline. Only benchmark mode takes
these timestamps. These numbers exclude the core and its source conversion
from `total`, and do not measure input-to-photon latency.

For `gfx`, benchmarks automatically profile individual gameplay frames.
For interactive sessions set `RETROFLUX_MIYOO_PROFILE=1` before launch
(defaults to `RETROFLUX_LAUNCH_LOG`; use `0` to disable). On clean exit
look for `Video` in stderr. To retain a chronological CSV as well, set
`RETROFLUX_MIYOO_TRACE` to a **new** file in a writable directory, e.g.
`/tmp/retroflux-trial-01.csv`. Existing files are never overwritten. Export
failures warn without failing gameplay. Interrupted trials are not reported. The
worker retains the first 4,096 gameplay pans and counts later omissions.
No file writes or percentile sorting occur during play.

Each row has a publication sequence, elapsed microseconds from the first
recorded tick to pan return, and the following wall times (not CPU time).
The summary prints p50/p95/p99/max in microseconds.

| Stage | Boundaries |
| --- | --- |
| `step` | Player tick to publication, including emulation, audio and source frame handling |
| `dispatch` | Publication to start of drawing the selected image |
| `draw` | Scale and composite into the logical RGB565 surface |
| `handoff` | End of drawing through the frontend pre-present callback |
| `flush` | Acquire a hidden page and flush the CPU cache (no separate DMA copy) |
| `submit`, `fence` | Issue MI_GFX blit, then wait for its fence |
| `mailbox` | Fence return to worker starting the pan, including scheduling and any previous pan wait |
| `pan` | Worker starting the pan to framebuffer pan return |
| `draw_to_pan`, `age` | Draw start or player tick, respectively, to pan return |
| `sample_interval`, `publish_interval`, `interval` | Time between consecutive recorded tick starts, publications or pan returns |

Intervals are zero in the CSV and excluded from percentiles at the start
of a sequence and after a presented menu. Sequence gaps count publications
not represented between those pans; they can include mailbox replacements,
so don't add the two counts. `replaced` counts timed submissions superseded
before the worker took them. Intervals over 25 ms flag long gaps for the
roughly 60 Hz GB workload, not proof that the LCD missed a refresh. Neither
`age` nor `pan` measures physical input-to-photon latency.

Compare the frame rate, stalls, audio underruns, drops and
timeouts only for completed runs with an audio report. A repeated title
sequence measures startup and idle emulation, not active gameplay. Alternate
conditions across runs, keep VNC off, and verify the CPU governor before and
after testing. The benchmark itself never changes clocks or startup files.

On the Mini Plus with Onion `07505ea5`, two 20-second GB cold starts at a
32 ms queue target produced 102 and 80 underruns. The same sequence had
none in two runs each at 48 and 64 ms, with the stock `ondemand` governor.
Three further trials per setting had one underrun total at 48 ms and none
at 64 ms. The Onion host requests 64 ms; LessUI and local mode retain 32 ms.
This is the queue target, not a measurement of end-to-end audio latency.

On the same setup, median `convert` time per frame was 7.69–7.75 ms in
C and 7.33–7.40 ms for a straightforward Rust loop (two trials each).
Reusing adjacent rows in Rust brought it to 3.82–3.92 ms across three
trials, with `total` at 6.00–6.09 ms instead of 9.76–9.87 ms in C.
These measurements are workload-specific: menu overlays and other cores
may have fewer repeated rows. SDL reported single buffering; a fast flip
return doesn't establish synchronization with the LCD.

On the same Mini Plus, three alternating pairs of 20-second GB trials
with a single build gave the following ranges (`ondemand`, VNC off).

| Measurement | SDL | MI_GFX |
| --- | ---: | ---: |
| Median interval between returns | 19.37–19.42 ms | 16.76 ms |
| p99 interval | 23.50–24.26 ms | 16.97–17.02 ms |
| Median draw start to return | 6.03–6.08 ms | 21.69–22.01 ms |
| Process CPU time (user + system) | 13.79–13.88 s | 11.58–11.74 s |

All six trials ran at 59.6–59.7 fps with no stalls or audio underruns.
Each native trial replaced one pending frame. The native pan blocked the
worker for a median 13.60–13.63 ms, while SDL returned almost immediately.
The steadier pan cadence came with about one extra frame of elapsed time
to return. Neither signal establishes physical latency or absence of tearing.
The hidden-page check passed when mapping the framebuffer from offset zero
and indexing page 1; mapping at page 1's offset returned incorrect pixels.
The launcher supplied 640×1440 at offset zero before and after each run;
MainUI resumed with 640×960.

Three further alternating pairs with MI_GFX compared RGBA handoff against
packed RGB565. Across the six cold starts, median `draw` went from
2.147–2.154 ms to 1.388–1.390 ms and process CPU time from 11.66–11.75 s
to 10.35–10.37 s. Median pan intervals stayed at 16.76 ms. All nine gaps
above 25 ms occurred in the first eight publications. Each trial had one
later mailbox replacement, without a corresponding long pan interval.
The copy into DMA memory took a median 0.79–0.81 ms, separate from the
roughly 2 ms fence wait. These are title-sequence results, not estimates
of battery life or physical display latency.

Three alternating pairs against `7306290` tested direct DMA drawing,
overlapping blits with pans and clearing bars during scaling. Process CPU
per 20-second trial fell from 10.45–10.61 s to 9.36–9.43 s (11% less on
average). Median `draw` fell from 1.391–1.395 ms to 1.157–1.160 ms.
All six ran at 59.7 fps without stalls or audio underruns. Pan intervals
over 25 ms increased from four to six across the three trials per build,
all by publication 26. Median frame age varied in both directions; the
benefit was CPU headroom, not a demonstrated latency reduction.

## Try the LessUI package

Run `mise run miyoo:package`. Back up the card and copy **only**
`target/miyoo/Tools/miyoomini/Retroflux.pak` to `Tools/miyoomini/Retroflux.pak`
on a LessUI card. This private test build includes the executable,
[launcher](../apps/retroflux-handheld/miyoo.sh) and a separate Pulse library.
Only install trusted ARMv7 hard-float cores in the pak's `Cores/` directory.
Don't bundle the SDK or firmware; review each core's license before sharing. Move any customized staging pak aside before packaging again.

**Upgrading?** [Back up the card and keep its existing library spelling](handheld.md#upgrade-an-existing-card).
If it has `Roms/`, copy `Roms/Pulse.pulse` into `Roms/pulse/` and loose Game
Boy games into `Roms/gb/`. Don't create `ROMs/` alongside it or overwrite an
existing demo. Press **Back** to dismiss the loose-game reminder. Install the
whole pak, not just the binary: supply [separate ARMv7 cores](handheld.md#trusted-libretro-core)
on each rebuild. Unexpected files in the staged `Cores/` stop the build.

Launch from **Tools → Retroflux**. The host requires a recognized
`LESSUI_DEVICE` and an existing library in `$SDCARD_PATH/ROMs`. It never
seeds Pulse on-device. For a no-ROM test copy the one-byte local Pulse file
into `ROMs/pulse/`. Saves use `$SAVES_PATH/Retroflux`; history and preferences
use `$USERDATA_PATH/Retroflux`. Removing the pak leaves them in place.

**Hardware checks still required:** verify loader compatibility (the build
imports `fcntl@GLIBC_2.28`), upright scanout and buffer reuse, physical
buttons and system shortcuts, speaker output, SD saves after relaunch, peak
memory and sustained Game Boy performance. The SDK dummy driver does not
emulate the customized SDL blitter or audio server. QEMU rates and dummy
audio underruns aren't measurements of the device.

## Architecture

The two executables share [storage and session lifecycle](../apps/retroflux-handheld/src/lib.rs)
and the same [presentation contract](../crates/retroflux-frontend/src/ui/graphics.rs).
The [host profile](../apps/retroflux-handheld/src/miyoo/profile.rs) translates
launcher and model information into display, input and audio requirements.
The launch plan requests packed RGB565 before playback starts. The
[frame channel](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/software/channel.rs) keeps
RGB565 submissions packed and expands them for an RGBA upload or save preview
only on demand. Other source formats still become RGBA.

The [software presenter](../crates/retroflux-frontend/src/ui/software.rs)
combines the [RGB565 scaler](../crates/retroflux-video/src/rgb565/scaler.rs)
and [software UI](../crates/retroflux-ui/src/render/software.rs). Game
rotation is applied before UI composition. A retained redraw uses the
original frame, not the previous output. The [SDL adapter](../apps/retroflux-handheld/src/miyoo/sdl.rs)
owns one of three outputs:

- **Direct RGB565** (local and LessUI): draw into the SDL surface. LessUI's
  SDL handles panel rotation and requires a DMA drain before reuse.
- **Rotated XRGB8888** (default on Onion): [scanout](../crates/retroflux-video/src/rgb565/scanout.rs)
  expands the RGB565 scene with a 180° turn, writing forward without
  framebuffer reads. Plain gameplay streams bottom-up rows; menus, overlays
  and diagnostic captures use a reusable composition buffer first.
- **MI_GFX** (explicit Mini Plus trial): draw into a DMA-backed RGB565
  surface and let the accelerator convert and rotate. The host owns
  fences, page selection, panning and mode restoration.

The small
[C shim](../apps/retroflux-handheld/src/miyoo/sdl.c) keeps SDL 1.2 macros,
surface layout and event unions on the SDK side of the ABI. On the Mini Plus, requesting 16 bpp
produced diagonal artifacts and a plain 32-bit blit appeared upside down. The [audio worker](../apps/retroflux-handheld/src/miyoo/audio.rs)
feeds SDL's callback using the shared queue, pacing and converter, and stops
callbacks before freeing their state.

## Source decisions

- [LessUI `0a55d5c1`](https://github.com/lessui-hq/LessUI/tree/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/miyoomini/platform)
  sets Cortex-A7 hard-float flags, maps keys and uses both direct rendering
  and accelerated blits. Its [launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/paks/LessUI/platforms/miyoomini/init.sh)
  distinguishes VGA and 560p and configures audio by variant.
- [LessUI's SDL fork `0e09195`](https://github.com/shauninman/SDL-1.2/blob/0e0919585f2f809471ba45bdc16624ef4e887bc0/src/video/SDL_video.c#L296-L411)
  can perform 180° rotation and format conversion on flip. LessUI sets
  `GFX_FLIPWAIT=1` and `GFX_BLOCKING=1`; the shadow allocation can fall back
  to asynchronous access. `--lessui` requires the vendor `MI_GFX_WaitAllDone`
  symbol and drains after every flip before reusing the surface. ARM/QEMU
  tests inject synchronization failures; the dummy driver doesn't perform DMA.
- [Onion `07505ea5`](https://github.com/OnionUI/Onion/blob/07505ea58c7bba698d6b9220ff43946a43cac76b/src/common/utils/sdl_direct_fb.h)
  has a direct framebuffer path with explicit rotation and evdev input.
  Its [SDL setup](https://github.com/OnionUI/Onion/blob/07505ea58c7bba698d6b9220ff43946a43cac76b/src/common/utils/sdl_init.h)
  requests a 32-bit hardware surface.
  Its [RetroArch patch `f9e959f7`](https://github.com/OnionUI/RetroArch-patch/blob/f9e959f7445d2ba0a4dd6279da41a095163767f2/src/gfx/drivers/miyoomini/gfx.c)
  manages blits and fences itself. Don't assume interchangeable SDL builds.
- [RetroArch `69a4f0e`](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/sdl_dingux_gfx.c#L797-L868)
  locks when required and presents pitched software frames and menu textures
  through SDL. These are frontend choices, not Libretro requirements.
