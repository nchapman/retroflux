# Architecture

The application is the composition root. The only common dependency of the runtime,
libretro adapter and platform services is `retroflux-core`. Its contracts contain
no native handles, C pointers, graphics types or external dependencies.

| Workspace path | Responsibility |
| --- | --- |
| [core](../crates/retroflux-core/src/lib.rs) | Session, host, software frames, stereo samples, control queries and AV changes |
| [runtime](../crates/retroflux-runtime/src/lib.rs) | Bounded stepping and ordered AV configuration history |
| [video](../crates/retroflux-video/src/lib.rs) | Last-frame capture and repeat presentations |
| [audio](../crates/retroflux-audio/src/lib.rs) | Stereo capture in submission order |
| [input](../crates/retroflux-input/src/lib.rs) | Replay one virtual controller snapshot per poll |
| [window](../crates/retroflux-window/src/lib.rs) | Reserved for native windows and events |
| [libretro](../crates/retroflux-libretro/src/lib.rs) | Dynamic loading, export validation and owned metadata |
| [libretro-sys](../crates/retroflux-libretro-sys/src/lib.rs) | Pinned public header and generated ABI declarations |
| [SDK](../crates/retroflux-sdk/src/lib.rs) | Safe core authoring API and native session adapter |
| [Pulse](../cores/pulse/src/lib.rs) | Deterministic test machine depending only on the SDK |
| [test host](../crates/retroflux-test-host/src/lib.rs) | Composition root for bounded SDK tests and examples |
| [libretro-export](../crates/retroflux-libretro-export/src/lib.rs) | Reserved for exporting SDK cores through the C ABI |
| [app](../apps/retroflux) | CLI and headless composition tests |

Native cores implement the runtime's session contract through the SDK.
The libretro adapter currently supports inspection only. The [SDK guide](../CORE_SDK.md) explains how
to use the native path without a window, dynamic library or emulator binary.

## Core inspection

The CLI treats an explicit `--core` path as permission to execute a trusted
native library. This is not a sandbox. The [loader](../crates/retroflux-libretro/src/loader.rs)
requests eager, local binding on Unix (`RTLD_NOW | RTLD_LOCAL`) so missing
imports can fail at load rather than during playback. It resolves all 25 exports,
checks the API version and copies static system info without installing callbacks
or invoking `retro_init`. Validation cannot prove that native signatures or
pointers are sound.

The header asks for statically allocated system info. The loader resets one
static output slot per query and immediately copies the result. Only the owner
thread can query it. The core must fill it synchronously without retaining the
pointer, reentering inspection or unwinding across the C boundary.

The handle stays on its opening thread. Once the OS loads a core, the loader
retains the mapping until process exit, even if validation fails or the handle
is dropped. Use a fresh process for the next core: native hooks may outlive
the handle. Owned metadata can outlive the handle without borrowing core memory.
Keep in-process loader tests in separate integration test binaries, as in the
[lifetime test](../apps/retroflux/tests/loader_lifetime.rs).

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
- Only the libretro loader and exporter depend on the raw ABI. Translate to the
  shared contracts rather than expose header types to platform services.
- Connect window events and display surfaces at the application boundary.
- The workspace forbids unsafe code by default. The app and libretro adapter
  deny it with local exceptions for explicit trusted loading (including the
  fixture test) and the loader module. Keep new exceptions narrow and audited. See the [callback safety plan](../PLAN.md#callback-safety).
