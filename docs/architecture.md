# Architecture

The application is the composition root. The only common dependency of the runtime,
libretro adapter and platform services is `retroflux-core`. Its contracts contain
no native handles, C pointers, graphics types or external dependencies.

| Workspace path | Responsibility in phase 0 |
| --- | --- |
| [core](../crates/retroflux-core/src/lib.rs) | Session, host, software frames, stereo samples, control queries and AV changes |
| [runtime](../crates/retroflux-runtime/src/lib.rs) | Bounded stepping and ordered AV configuration history |
| [video](../crates/retroflux-video/src/lib.rs) | Last-frame capture and repeat presentations |
| [audio](../crates/retroflux-audio/src/lib.rs) | Stereo capture in submission order |
| [input](../crates/retroflux-input/src/lib.rs) | Replay one virtual controller snapshot per poll |
| [window](../crates/retroflux-window/src/lib.rs) | Reserved for native windows and events |
| [libretro](../crates/retroflux-libretro/src/lib.rs) | Reserved for safe session adaptation and callback routing |
| [libretro-sys](../crates/retroflux-libretro-sys/src/lib.rs) | Reserved for raw ABI declarations |
| [app](../apps/retroflux) | CLI and headless composition tests |

## One headless run

The application borrows four independent services into a `Host` and passes it
and an initialized `Session` to `run_steps`. The session can poll input, query a
port and control, change the AV configuration and submit video and audio.
Execution returns on budget exhaustion, shutdown or the first error. Do not
resume after shutdown or failure. This runner has no wall clock or pacing.

Frame data is borrowed only for the call. The recorder owns a copy, including
row padding. Audio counts are stereo frames. The AV history accepts complete,
valid configurations in order; a rejected configuration leaves history intact.
Audio and AV history grow with the run and are intended for bounded tests,
not real-time playback.

## Dependency rules

- Keep the runtime independent of both concrete platform crates and the loader.
- Only the libretro adapter depends on the raw ABI. It must translate to the
  shared contracts rather than expose header types to platform services.
- Connect window events and display surfaces at the application boundary.
- All packages inherit the workspace ban on unsafe code. Introducing FFI requires
  an explicit, audited exception in the relevant package, not a workspace-wide
  relaxation. See the [callback safety plan](../PLAN.md#callback-safety).
