# Hardware frame benchmark

## Presentation gate

Test the path a player gets **without a transfer override**. A direct blit
that omits composition can measure a lower bound, not a replacement renderer.
Before accepting a renderer optimization:

1. Run `mise run check`. On Linux Wayland with desktop GL, EGL, Vulkan,
   `cc` and GL headers, run `mise run hardware:check`. This opens real windows.
   The GL CLI case requires same-device playback with the menu enabled and
   two shader passes. A second GL test opens F1 while paused and checks a
   save preview against the original pixels under an all-black shader.
2. Check both GL and Vulkan pixel results, not just frame counters. The gate
   exercises retained frames, orientation, multipass effects, overlay order,
   resize, redraw and unfiltered capture. For each changed backend, also
   run the matching fixture below with and without `--game-menu --shader
   examples/shaders/scanlines.wgsl` (use an absolute shader path outside
   the checkout). Confirm same-device presentation and no steady-state
   readbacks. Enabling the menu is not proof that opening it works.
3. Compare matched workloads. Keep setup, active features, output dimensions
   and pacing fixed. Report the tested paths and remaining gaps. Synthetic
   fixtures do not establish real-core compatibility. If hardware is missing,
   mark that gate unverified; don't substitute a forced transfer path.

On Linux Wayland, `mise run sdk:graphics` also runs the compiled Pulse export
in six fresh desktop sessions: GL Core and Vulkan with `auto`, `gpu` and
`cpu` transfer. Each run must use the requested API for 30 frames. `auto`
requires native presentation; both `auto` and `gpu` require zero readbacks.
`cpu` requires 30 readbacks. Window draws are asynchronous.

A separate GLES-only Pulse run uses automatic selection, the game menu
and a scanline shader. It requires an actual GLES renderer, a live window
and 30 readbacks. This is not a GPU-transfer gate. Use
`mise run sdk:graphics:gles` to repeat the [GLES checks](sdk-video.md#opengl-es)
without the external-FD tests.

In a separate instrumented Wayland run on Intel Lunar Lake, the ES 2.0
export ran on Mesa ES 3.2 with two scanline passes. The probe opened the
menu with F1, resized from 1000×750 to 620×410, redrew paused, saved and
resumed. At step one the decoded 16×8 preview and unfiltered snapshot
both matched Pulse's green column on black. The session finished with 90
steps and 90 display readbacks. This exercised the window handlers, not
physical input. The automated 30-frame check doesn't drive the menu.

On macOS with MoltenVK, `mise run sdk:graphics:macos-vulkan` loads a
Vulkan-only Pulse export in a fresh desktop session with a shader and the
game menu enabled. Automatic negotiation must deliver the Vulkan interface,
30 readbacks and a live window. Software fallback does not pass. This test
does not exercise menu interactions or claim GPU sharing.

## GL benchmark

On Linux, from the checkout:

```sh
mise run hardware:bench
```

This builds the release frontend and a contentless C core with `cc`, the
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

Set `RETROFLUX_BENCH_SHADER` to an absolute [effect](cli.md#video-output) path,
for example `"$PWD/examples/shaders/scanlines.wgsl"`, to repeat each
windowed case with that effect. The unmodified
case runs first. Use the same effect across trials and record its identity.
The runner passes the value as a single argument, not a shell command.

The [fixture](../tools/hardware-bench.c) clears the framebuffer and moves an
amber bar across the upper half of a blue background. It submits one new GL
frame per step at 640×480 and then 1280×960. It doesn't emulate a game, query
buttons or generate sound. The [runner](../apps/retroflux/tests/hardware_bench.rs)
uses a fresh working directory per process, disables save RAM, and neither
loads content nor supplies input. Leave the windows visible, don't resize them
or press shortcuts, and keep the same display settings between trials.

## Read the results

Each case runs `retroflux run --hw-render glcore --frames 180` with a
compatibility report. The modes measure different workloads:

- **headless:** unpaced GL rendering and CPU readback, no display upload.
- **cpu:** `--video-transfer cpu` forces readback before window presentation.
- **gpu:** `--video-transfer gpu` requires GPU sharing. An unsupported path is
  a failed case, not a CPU timing labeled as GPU.
- **auto** (separate run): no transfer flag; require same-device composition.

The windows use `--mute --no-gamepads` and normal 60 Hz core pacing. The
runner checks the frame budget, presentation count, fresh output count and
at least one window draw. `Display` can differ from `Video`: the window can
skip intermediate images or redraw the same one. Counts don't prove pixel
identity. Inspect the moving bar as a visual sanity check.

The runner also verifies the transfer counts. `ms/callback` measures mean
elapsed time spent handling a new hardware frame, including first-use setup,
synchronous waits, readback/conversion or GPU submission. It excludes emulation,
later asynchronous GPU work and frame pacing. It includes the swap or present
call **only for same-device presentation**, so don't use it to compare total CPU costs.
Use a GPU profiler to attribute actual shader cost.

Wall time starts just before launching each CLI process and ends after it
exits. It includes context creation, startup, pacing and teardown, but not
compilation. Milliseconds per core frame divides this time by 180, **not** by
the display count. Compare CPU and GPU windows at the same resolution; check
`Display` and `Timing` alongside elapsed time. Similar wall times under pacing
don't establish equal transfer cost. These aren't GPU timestamps, frame latency
or peak throughput. Don't subtract the unpaced baseline to estimate upload cost.

For comparisons, warm up once, then repeat the whole task several times and
report the median and spread per case. Record the revision, GPU, driver,
display refresh and scale, and whether a software renderer was used. Don't
include private paths or raw system logs.

## Compare windowed frontends

Use the same contentless shared object for each frontend. The
[GL core](../tools/hardware-bench.c) and [Vulkan core](../tools/vulkan-bench.c)
render the same moving bar. Vulkan submits a command buffer per sync index
and checks a GPU event on first reuse to catch ignored commands. Build with
the checkout's libretro.h and a trusted [RetroArch 1.22.2 source tree](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
(`RA`) for libretro_vulkan.h and the Vulkan headers:

```sh
for api in glcore vulkan; do
    source=hardware
    if test "$api" = vulkan; then source=vulkan; fi
    cc -std=c11 -O2 -fPIC -shared -DWIDTH=1280 -DHEIGHT=960 \
        -Icrates/retroflux-libretro-sys -I"$RA/libretro-common/include" \
        -I"$RA/gfx/include" "tools/$source-bench.c" -o "$OUT/${api}_libretro.so"
done
```

Use an empty temporary directory for `OUT` and separate disposable profiles.
For each API, set RetroArch's `video_driver` to that API, disable audio, shaders,
smoothing, threaded video, gamepads, OSD and saving configuration. Use vsync.
Match **physical** window sizes, not just source resolution: for example,
800×600 logical on a 125% Wayland display is 1000×750 physical. Check the
actual surface sizes before timing. From the profile directory, run:

```sh
core="$OUT/${api}_libretro.so"
retroarch -v -c "$PWD/$api.cfg" -L "$core" --max-frames=210
retroflux run --core "$core" --no-save-ram --compatibility-report --mute \
    --no-gamepads --frames 210
```

Check for `Native present call` on Wayland. To isolate the cost of the
wgpu bridge, repeat with `WGPU_BACKEND=vulkan` and `--video-transfer gpu`. Compare process CPU per frame and
host sample-to-call timing, not the callback durations alone.

The [timer](../tools/hardware-timing.h) samples at return from each video
callback. The `hardware-bench:` line covers 180 intervals after 30 warmup
frames: paced FPS, process CPU per frame across all threads and the p95
interval between callbacks. Compare the same API across frontends. Rotate
run order and report spread. Check for Vulkan event confirmations, 210 GPU
transfers and zero Retroflux readbacks. Disable validation and tracing when
timing. These figures don't measure GPU time, input-to-display latency or
unpaced throughput; one frontend may queue a draw that another has finished.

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

## Vulkan transfer benchmark

On Linux, run `mise run vulkan:bench` with a Vulkan GPU that supports external
memory and semaphore FDs. The producer and wgpu must select the same GPU and
driver. No window, ROM or installed core is needed. An unavailable sharing
path fails the test rather than falling back to CPU transfer.

The [fixture](../crates/retroflux-libretro/src/loader/vulkan/bench.rs) reuses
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
