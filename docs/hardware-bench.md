# Headless hardware frame benchmark

On Linux, from the checkout:

```sh
mise run hardware:bench
```

This builds the release frontend and a contentless C core with `cc`, the
[pinned libretro header](clean-room.md#libretro-api-1) and `GL/glcorearb.h`.
It requires [surfaceless EGL and desktop GL 3.3](compatibility.md#flycast-on-linux),
not a display or GPU sharing with a window presenter.

The [fixture](../tools/hardware-bench.c) clears the framebuffer and moves an
amber bar across the upper half of a blue background. It submits one new GL
frame per step at 640×480 and then 1280×960. It doesn't emulate a game, query
buttons or generate sound. The [runner](../apps/retroflux/tests/hardware_bench.rs)
uses a fresh working directory per process, disables save RAM, and neither
loads content nor supplies input.

## Read the results

Each case uses `run --headless --hw-render glcore --frames 180` with a
compatibility report. The runner checks the full budget, fresh video output
and one CPU readback per frame. These counts don't prove pixel identity.

`ms/callback` measures mean elapsed time handling a new hardware frame,
including first-use setup, synchronous waits and readback/conversion.
Wall time starts just before launching each CLI process and ends after it
exits. It includes context creation, startup and teardown, not compilation.
Milliseconds per core frame divides this time by 180. These unpaced runs
don't measure display latency or [library playback](library.md#launch-games).

For comparisons, warm up once, then repeat the whole task several times and
report the median and spread per case. Record the revision, GPU, driver and
whether a software renderer was used. Don't include private paths or raw
system logs.
