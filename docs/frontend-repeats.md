# Software frame repeats (P10)

**Keep Retroflux strict after the first image.** RetroArch continued when the
core skipped `GET_CAN_DUPE`; Retroflux rejected the repeat. The diagnostic
establishes a difference, not a need to accept it. Revisit if a trusted
software core needs this behavior in normal play. Any exception would still
need a repeat-capable sink and an image from the current timeline.

## Contract and source

The [pinned header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L787-L795)
distinguishes an available environment command from the boolean it writes.
[The `retro_run` note](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L10005-L10008)
describes passing `NULL` for a dropped frame when duping is supported. It
doesn't prescribe how a frontend must handle an omitted query.

In [RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576):

- `runloop.c:1387–1390,7707` answers true and routes video to
  `video_driver_frame`. The answer doesn't arm a per-core permission.
- `gfx/video_driver.c:3780–3784,4091–4115,4324–4332` retains the last non-null
  data pointer but updates dimensions and pitch. When rendering, it passes
  the null input on to the driver, not the cached pointer.
- The null driver simply succeeds (`gfx/video_driver.c:310–311`). As a
  separate source example, GL Core keeps the software texture index and skips
  the CPU upload on null (`gfx/drivers/gl3.c:3791–3821,3834–3849`). The run
  below tested callback acceptance, **not** visible output or GL Core.

## Paired diagnostic

On macOS ARM64, I verified the cached [release pin](compatibility.md#phase-3-retroarch-oracle)
(executable SHA-256, signature and architecture). I used Retroflux based on
`947a041` and the same locally built [diagnostic core](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/observe.rs)
with this change for both frontends. Release binary SHA-256 values:

- Retroflux: `633f45f1f6be59017be70eb27272378415930d1ac13ced12d0a2ba58380cdfd9`
- Diagnostic: `3a413e7b20062717dee7f674b5e6bc32a21ff2e75adb2b0d8704b920c2f22370`

For each frontend and `RETROFLUX_SCENARIO` below, use a fresh isolated home
and `RETROFLUX_TRACE` file as in the [oracle runner](../tools/oracle/src/main.rs).
Run without content, capped at four frames. Use the [fixture configuration](../tests/compatibility/retroarch.cfg)
with autosave off and null video/audio for RetroArch (`--config CFG -L CORE
--max-frames 4`); use `run --core CORE --headless --frames 4 --system-dir system
--save-dir save` for Retroflux.

Frame 0 submitted 2×2 RGB565 pixels, pitch 6. Frame 1 passed `NULL` with the
same dimensions and pitch. Only the control queried support first.

| Scenario | RetroArch | Retroflux |
| --- | --- | --- |
| `observe` | Query accepted, supported; reached frame 2 and shutdown, exit 0 | Same; three presentations, exit 0 |
| `observe-unnegotiated` | Reached frame 2 and shutdown, exit 0 | `unavailable or unnegotiated duplicate frame`; unloaded and deinitialized before frame 2, exit 1 |

The [observation tests](../apps/retroflux/tests/observations.rs) cover these
separate steps. The [session diagnostic](../apps/retroflux/tests/diagnostic.rs)
also checks two callbacks in one step (one presentation), startup and reset
nulls (no stale presentation), and loss of the repeat source. The
[software callback](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/callbacks.rs)
skips null updates while running before new pixels arrive. Afterward it
requires both negotiation and a successful [sink repeat](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/video.rs).
No hardware behavior or native SDK contract changed.
