# Hardware frame benchmark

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
compatibility report. The three modes measure different workloads:

- **headless:** unpaced GL rendering and CPU readback, no display upload.
- **cpu:** `--video-transfer cpu` forces readback before window presentation.
- **gpu:** `--video-transfer gpu` requires GPU sharing. An unsupported path is
  a failed case, not a CPU timing labeled as GPU.

Both windows use `--mute --no-gamepads` and normal 60 Hz core pacing. The
runner checks the frame budget, presentation count, fresh output count and
at least one window draw. `Display` can differ from `Video`: the window can
skip intermediate images or redraw the same one. Counts don't prove pixel
identity. Inspect the moving bar as a visual sanity check.

The runner also verifies the transfer counts. `ms/callback` measures mean
elapsed time spent handling a new hardware frame, including first-use setup,
synchronous waits, readback/conversion or GPU submission. It excludes emulation,
later asynchronous GPU work, frame pacing, presentation and shader execution.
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
  including the producer fence and any backpressure from prior frames.
- **fence** (p50/p95) measures just the wait after producer submission. It
  includes queue dependencies, not just time executing the copy. These
  percentiles are computed separately; don't subtract them.

This isolates steady-state transport, not emulation, rendering, presentation
or GPU timestamps. For comparisons, use the same power source and profile,
warm up both builds, alternate their order and compare multiple trials.
