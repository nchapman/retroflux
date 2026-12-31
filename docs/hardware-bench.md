# Hardware frame benchmark

For handheld GLES measurements, see [Zero software-core comparisons](zero-performance.md).

## Presentation gate

Test the path a player gets **without a transfer override**. A direct blit
that omits composition can measure a lower bound, not a replacement renderer.
Before accepting a renderer optimization:

1. Run `mise run check`. On Linux Wayland with desktop GL, EGL, Vulkan,
   `cc` and GL headers, run `mise run hardware:check`. This opens real windows.
   Independent GL tests check offscreen transfer and native playback, so
   an unavailable sharing extension cannot mask the menu result. Offscreen
   transfer still requires GPU frames without readbacks.
   The native case drives the shared frontend worker with two shader passes,
   opens the pause menu, redraws without stepping, and checks a save
   preview against the original pixels under an all-black final shader.
2. Check both GL and Vulkan pixel results, not just frame counters. The gate
   exercises retained frames, orientation, multipass effects, overlay order,
   resize, redraw and unfiltered capture. Compare the same workload with and
   without effects. Confirm same-device presentation and no steady-state
   readbacks. Enabling the menu is not proof that opening it works.
3. Compare matched workloads. Keep setup, active features, output dimensions
   and pacing fixed. Report the tested paths and remaining gaps. Synthetic
   fixtures do not establish real-core compatibility. If hardware is missing,
   mark that gate unverified; don't substitute a forced transfer path.

On Linux Wayland, `mise run sdk:graphics` also runs the compiled Pulse export
in six fresh desktop sessions: GL Core and Vulkan with `auto`, `gpu` and
`cpu` transfer. Each run must use the requested API for at least 30 frames. `auto`
requires native presentation; both `auto` and `gpu` require zero readbacks.
`cpu` requires a readback for each frame. Window draws are asynchronous.

A separate GLES-only Pulse run uses automatic selection, the game menu
and a scanline shader. It requires an actual GLES renderer, a live window
and at least 30 readbacks. This is not a GPU-transfer gate. Use
`mise run sdk:graphics:gles` to repeat the [GLES checks](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/sdk-video.md#opengl-es)
without the external-FD tests.

In a separate instrumented Wayland run before the library migration on Intel Lunar Lake, the ES 2.0
export ran on Mesa ES 3.2 with two scanline passes. The probe opened the
menu with F1, resized from 1000×750 to 620×410, redrew paused, saved and
resumed. At step one the decoded 16×8 preview and unfiltered snapshot
both matched Pulse's green column on black. The session finished with 90
steps and 90 display readbacks. This exercised the window handlers, not
physical input. The automated 30-frame check doesn't drive the menu.

On macOS with MoltenVK, `mise run sdk:graphics:macos-vulkan` loads a
Vulkan-only Pulse export in a fresh desktop session with a shader and the
game menu enabled. Automatic negotiation must deliver the Vulkan interface,
at least 30 GPU frames, zero readbacks and a live window. Without a shared
GPU context, a separate session must still use Vulkan and read back every
frame. [Test the packaged runtime](macos.md#vulkan-in-the-app) with
`mise run macos:check`. `mise run sdk:graphics`
checks OpenGL Core on macOS with the same transfer requirement. These
tests do not exercise menu interactions.

## When frames cross to the CPU

- Native Linux GL/Vulkan presentation, the Linux GPU bridge and shared
  handheld GLES keep display frames on the GPU. A GPU blit or mailbox copy
  is not a host readback. Repeats reuse the last image; Vulkan still retires
  commands and signals any reuse semaphore.
- On macOS, GL Core blits to an IOSurface and Vulkan copies into an
  exportable MoltenVK image. Metal copies either into a retained display
  texture. This avoids CPU pixel transfers, not synchronization. See
  [hardware transfer and effects](architecture.md#hardware-transfer-and-effects).
- Desktop GLES and unshared fallback displays still need
  CPU pixels. If a sink declines a transferred GPU frame, capture the
  display lease rather than reading the core image after returning it.
- Manual state saves can request an unfiltered preview. Opening the menu
  or reading an existing preview doesn't capture a new frame. Software
  frames start in CPU memory; uploading them isn't readback.
- The [libretro callback](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/callbacks.rs)
  lets the headless CLI and Lab timing worker count a new frame without
  fetching pixels. GL finishes rendering; Vulkan validates the image,
  submits core work and waits on a fence even for direct queue submissions.
  This isn't a duplicate or a skipped guest step. Pixel sinks, verification,
  SDK offscreen capture and `--compatibility-report` retain their transfers.

This is host policy. At RetroArch `69a4f0ea`, [GL screenshots](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L4152-L4175)
and [Vulkan readback](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L5089-L5110)
are also separate from ordinary display. The [Vulkan interface](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro_vulkan.h#L442-L479)
still requires command submission and queue synchronization.

## Frontend regression checks

Use two **trusted Git checkouts** on the same idle machine, with the same
compiler, release settings, power mode and display settings. Both builds run
native code. Use an absolute path to the baseline; local edits count. Each checkout
builds into its own `target/` regardless of `CARGO_TARGET_DIR`. Start
by comparing the current build against itself to estimate noise.

```sh
mise run frontend:bench -- --base .
mise run frontend:bench -- --base /path/to/baseline --json /tmp/frontend-pairs.json
```

On Linux (GNU `/usr/bin/time`) and macOS, this builds both sides before
measuring, uses the **same software Pulse core** from the candidate in both
and needs no ROM, display or sound device. Each row is lower-is-better:

- `pulse.launch_ms`: process launch through one headless frame and exit.
  Includes loader, report and teardown, **not** time to first visible pixel.
  `pulse.600000_ms` measures the same unpaced CLI through 600,000 frames.
  `pulse.peak_bytes` uses a separate long run under the system time utility.
  Missing presentations, unexpected sample counts, hardware or repeats fail.
- `audio.*.us_step`: streaming conversion, queue and simulated rendering
  from [four source rates](audio-quality.md#device-free-comparison) to 48 kHz.
- `video.*.us_frame`: software XRGB conversion and handoff, or RGB565
  handoff and Fit scaling to each named size. These isolated stages aren't
  concurrent with the headless run; don't add their times to it.

For real windowed measurements **instead**, append `--macos-vulkan` with
the [Vulkan prerequisites](#macos-vulkan-readback-baseline) on both sides.
Both need the six-case harness introduced in `caad95a`. It checks readback
counts and measures CPU/frame, p95 frame interval, callback time and peak
RSS per case. Don't compare readback with a GPU sharing path as if they
were identical work.

After an unmeasured warmup per side, the driver alternates AB/BA over six
pairs (override with even `--pairs` ≥ 4). It reports both medians, the
median **within-pair** percentage change and its median absolute deviation
(MAD). Exit status is nonzero on execution or evidence errors, or if any
row slows by at least 5% (`--threshold`), exceeds twice its MAD and is
slower in at least 75% of pairs. Recheck flags on a quiet host before
attributing them to code; a noisy run isn't evidence of equivalence.
The optional new JSON file retains the two revisions, dirty flags and raw
pairs in baseline/candidate order. Keep results outside the checkout.
The Apple Silicon desktop executable uses chained fixups to reduce the
resident memory cost of linking the shader compiler even in headless runs.
The [Big Sur loader](https://github.com/apple-oss-distributions/dyld/blob/dyld-832.7.1/src/ImageLoaderMachOCompressed.cpp)
handles these relocations. The linker option is scoped to the app binary,
not to cores, SDK consumers or other platforms.

`mise run check` tests the comparison logic, not wall-clock thresholds.

## GL benchmark

On Linux, from the checkout:

```sh
mise run hardware:bench
```

This builds the release frontend and a synthetic C core with `cc`, the
[pinned libretro header](clean-room.md#libretro-api-1) and `GL/glcorearb.h`.
The default run needs surfaceless EGL, desktop GL 3.3, a display and a driver
that supports GPU sharing with the window presenter. To run fewer cases:

```sh
# No window; still requires GL and EGL.
RETROFLUX_BENCH_MODE=headless mise run hardware:bench
# Headless plus CPU transfer in a window, without requiring GPU sharing.
RETROFLUX_BENCH_MODE=cpu mise run hardware:bench
# Ordinary Wayland playback; require the same-device presenter.
RETROFLUX_BENCH_MODE=auto mise run hardware:bench
```

Set `RETROFLUX_BENCH_SHADER` to an absolute [effect](../examples/shaders/scanlines.wgsl) path,
for example `"$PWD/examples/shaders/scanlines.wgsl"`, to repeat each
windowed case with that effect. The unmodified
case runs first. Use the same effect across trials and record its identity.
The runner passes the value as a single argument, not a shell command.

The [fixture](../tools/hardware-bench.c) clears the framebuffer and moves an
amber bar across the upper half of a blue background. It submits one new GL
frame per step at 640×480 and then 1280×960. It doesn't emulate a game, query
buttons or generate sound. The [runner](../apps/retroflux/tests/hardware_bench.rs)
uses temporary storage. The headless case is contentless. Windowed cases
supply a dummy content identity so they can use the same library, settings
and save paths as a real game. Leave windows visible and keep display
settings fixed between trials.

## Read the results

The headless CLI runs `run --headless --hw-render glcore --frames 180`
without pacing. The windowed cases use the [shared frontend worker](architecture.md#windowed-playback)
with a test window, no audio device and normal 60 Hz pacing. They run for at
least 210 steps so the fixture can measure 180 intervals after warmup. The
diagnostic choices below are **not** player CLI flags:

- **cpu:** read back each frame before window presentation.
- **gpu:** require GPU sharing; an unsupported path fails rather than falling back.
- **auto** (separate run): require same-device Wayland composition.

A window can skip intermediate images or redraw the same one. Counts don't
prove pixel identity. Inspect the moving bar as a visual sanity check.

The runner also verifies the transfer counts. `ms/callback` measures mean
elapsed time spent handling a new hardware frame, including first-use setup,
synchronous waits, readback/conversion or GPU submission. It excludes emulation,
later asynchronous GPU work and frame pacing. It includes the swap or present
call **only for same-device presentation**, so don't use it to compare total CPU costs.
Use a GPU profiler to attribute actual shader cost.

Headless wall time includes process startup and teardown, not compilation.
Do not subtract this unpaced baseline from a paced run to estimate upload
cost. Warm up once, repeat the task and report the median and spread per
case. Record the revision, GPU, driver, refresh, scale and whether a software
renderer was used. Don't include private paths or raw system logs.

## Compare windowed frontends

The following measurements used the former standalone windowed player,
not the current library. They retain context for the design and are not a
performance claim about the shared worker. The [GL](../tools/hardware-bench.c)
and [Vulkan](../tools/vulkan-bench.c) fixtures render the same moving bar.
For new comparisons, match output dimensions, pacing and active features.
Use the same fixture revision in both hosts and measure process CPU per
frame separately from frame intervals.

### Linux comparison at 618e6a7

Six interleaved release runs per case, Intel Lunar Lake, Mesa 26.3.3,
AC power, balanced profile, 60 Hz Wayland at 125%, 1280×960 core and
1000×750 surface. Values are medians across runs, in milliseconds. The
CPU range is min–max across runs. Callback time is the Retroflux report
over all 210 frames, including setup; the other columns use the core timer.

| API and frontend | Process CPU/frame (range) | p95 interval | Transfer/callback |
| --- | ---: | ---: | ---: |
| GL RetroArch 1.22.2 | 0.515 (0.441–0.609) | 17.59 | — |
| GL Retroflux f5b008e | 1.025 (0.849–1.693) | 17.11 | 0.393 |
| GL Retroflux 618e6a7 | 1.074 (0.871–1.246) | 17.13 | 0.364 |
| Vulkan RetroArch 1.22.2 | 0.518 (0.365–0.607) | 16.98 | — |
| Vulkan Retroflux f5b008e | 0.971 (0.860–1.176) | 17.12 | 1.245 |
| Vulkan Retroflux 618e6a7 | 1.166 (0.870–1.313) | 17.28 | 0.459 |

All held about 60 FPS. Rotating fences reduced typical Vulkan callback
time, **not** reliably CPU cost or latency. One Vulkan run averaged
7.324 ms/callback and 23.494 ms median sample-to-present-call, including
16.201 ms from publication to that call. An earlier six-run batch before
the duplicate and error-path refinements had lower median CPU than the
baseline on both APIs. The direction changed; the gap to RetroArch did not.

A separate six-run comparison measured **host time to the present call**.
Retroflux reports input sampling to present. For RetroArch, temporary
timestamps bracketed the fixture's input poll and entry to GL swap or
Vulkan queue present. These start points differ slightly; neither measures
scanout. Medians of per-run p50/p95 in ms were:

| API | RetroArch | Retroflux | Retroflux p50 range |
| --- | ---: | ---: | ---: |
| GL | 0.258 / 0.474 | 2.242 / 3.319 | 0.907–6.449 |
| Vulkan | 0.237 / 0.417 | 12.033 / 13.010 | 0.902–32.645 |

On Vulkan, median publication-to-present-call alone was 11.812 ms. Even
a 0.156 ms callback run had 12.814 ms median publication-to-call time.
Measure the handoff and surface acquisition as well as GPU transport when
evaluating a replacement.

Two disposable GLFW experiments used the same scene and dimensions, but
not Retroflux's player, effects or window event loop. One sampled the GL
FBO directly; the other submitted core and fullscreen draw commands together
on the same Vulkan device. Median CPU/frame was 0.315 ms (GL) and 0.440 ms
(Vulkan). These are feasibility probes, **not** timings for a Retroflux
backend. They don't isolate the cost of the copies. See the
[direct presentation investigation](clean-room.md#direct-presentation-on-linux).

### Direct presentation on Wayland

**Historical experiment at 6ca0ec6.** The native column bypassed menus,
shaders and retained-frame redraws. It is not the cost of normal playback.

Repeated the 1280×960 comparison on the same system, six runs per case,
using all six orderings of RetroArch 1.22.2, the Retroflux GPU bridge at
`e440f9a` and native Retroflux. Wayland traces outside the timed runs confirmed
1000×750 XRGB8888 buffers for all three. Values are medians across runs in
milliseconds. The CPU range is min–max. The final column is Retroflux's
host sample-to-present-call p50/p95 over 210 steps, **not** scanout.

| API and frontend | Process CPU/frame (range) | p95 interval | Sample to call |
| --- | ---: | ---: | ---: |
| GL RetroArch | 0.486 (0.449–0.593) | 17.74 | — |
| GL bridge | 1.101 (0.678–1.676) | 17.10 | 5.897 / 7.669 |
| GL native | 0.412 (0.359–0.645) | 17.00 | 0.067 / 0.177 |
| Vulkan RetroArch | 0.424 (0.382–0.577) | 16.97 | — |
| Vulkan bridge | 0.982 (0.841–1.357) | 17.00 | 6.525 / 7.514 |
| Vulkan native | 0.503 (0.336–0.598) | 16.99 | 0.359 / 0.558 |

All ran at 59.6–60.1 FPS. Every native run presented 210 frames without
readback. Compared with the bridge, median process CPU fell 63% on GL and
49% on Vulkan. GL was below RetroArch's median, Vulkan was 0.079 ms above.
The ranges overlap; this doesn't establish a consistent win on either API.
An earlier batch with redundant Wayland frame callbacks and a Vulkan memory
barrier also put native GL below RetroArch (0.448 vs 0.533) and Vulkan above
(0.541 vs 0.483).

A separate Vulkan check interleaved six runs each of native, native with
Mesa's `MESA_VK_WSI_PRESENT_MODE=fifo` override, and RetroArch. Median
CPU/frame was 0.513, 0.527 and 0.529 ms respectively. Changing present
mode didn't reliably recover the gap, and the ordering against RetroArch
reversed. These synthetic cores test the presentation path, not emulator
performance, shader chains, audio or real game compatibility.

### Default Wayland composition

Three interleaved runs per case against ordinary playback at `6ca0ec6`
on the same Intel Wayland system, 1280×960 fixture, 210 steps, AC power.
The effects case enables the game menu and one scanlines pass; the menu
is closed during timing. Both builds reported 210 GPU frames and zero
readbacks. Values are median process CPU ms/frame (range) and median
per-run sample-to-present-call p50 in ms, not GPU or display latency.

| Workload | Previous default | Same device | Sample to call, before → after |
| --- | ---: | ---: | ---: |
| GL | 1.158 (1.150–1.261) | 0.611 (0.586–0.651) | 8.475 → 0.333 |
| GL + effects | 0.869 (0.562–1.209) | 0.534 (0.422–0.994) | 2.589 → 0.232 |
| Vulkan | 0.875 (0.847–1.299) | 0.605 (0.533–0.742) | 2.523 → 0.465 |
| Vulkan + effects | 0.886 (0.774–1.373) | 0.503 (0.489–0.517) | 12.190 → 0.342 |

Compare within rows. The small samples and overlapping GL effects ranges
don't support claims about shader cost or parity with RetroArch.

## Vulkan host conversion

In the [SDK checkout](https://github.com/nchapman/retroflux-sdk),
`mise run vulkan:bench:copy` compares the previous copy-then-convert
loop with direct conversion into native-endian opaque XRGB. It checks the
bytes first and alternates order for 11 pairs. On an M4 Max (macOS arm64,
Rust 1.99.0 release), one run gave these median µs/frame:

| Input | 320×240 | 1280×960 | 2560×1920 |
| --- | ---: | ---: | ---: |
| RGBA | 35.2 → 3.9 | 552 → 85 | 2233 → 345 |
| BGRA | 15.3 → 3.7 | 241 → 76 | 971 → 345 |

This isolates CPU conversion with reused host buffers. Real mapped memory,
GPU synchronization, texture upload and presentation aren't measured.
[RetroArch's viewport readback](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L5805-L5930)
also converts from staging memory. Its [Vulkan presentation path](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L4844-L4865)
can consume the core's Vulkan view directly. Neither choice is a libretro
requirement. Retroflux uses a separate Metal mailbox rather than depending
on the core to create exportable textures.

## macOS Vulkan readback baseline

On a logged-in macOS desktop with MoltenVK, Python 3 and the Vulkan SDK
headers, set `CPATH` to include both the SDK include directory and
`libretro-common/include` from RetroArch
`69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576` (for `libretro_vulkan.h`).
Run `mise run vulkan:bench:macos`. No ROM is needed.

Each child runs the [synthetic core](../tools/vulkan-bench.c) through the
windowed player at 320×240, 1280×960 or 2560×1920, with scanlines off or on.
The task runs the six cases twice: first forcing one readback per frame,
then requiring one Metal transfer per frame and **zero readbacks**. Both
require GPU command execution. Compare
process CPU/frame, paced frame interval p95 and peak process RSS through
frame 210 (including startup). Timing covers 180 intervals after 30 warmup
frames, not GPU execution alone or capture-to-display latency. RSS is not
a GPU allocation count. Repeat on the same idle machine and confirm with
authorized PSX workloads separately.

## Vulkan transfer benchmark

The original Linux benchmark used a Vulkan GPU that supports external
memory and semaphore FDs. The producer and wgpu must select the same GPU and
driver. No window, ROM or installed core is needed. An unavailable sharing
path fails the test rather than falling back to CPU transfer.

The [fixture](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/bench.rs) reuses
a two-color Vulkan image, warming up for 30 transfers and measuring 180
unpaced transfers per size and orientation. It drops each display lease
immediately and checks a separate capture outside the timed loop. The test
also checks that three retained BGRA frames keep their orientation when the
flip setting changes. Timings are in microseconds:

- **transfer** (p50/p95/p99) measures the host call through display submission,
  including any backpressure from prior frames.
- **fence** (p50/p95) measures the wait before reusing the next sync index,
  not completion of the frame just submitted. It includes queue dependencies,
  not just time executing the copy. These
  percentiles are computed separately; don't subtract them.

This isolates steady-state transport, not emulation, rendering, presentation
or GPU timestamps. For comparisons, use the same power source and profile,
warm up both builds, alternate their order and compare multiple trials.
