# Frame intent and rollback states

Use `frame.execution()` for host hints, not guest input. Ordinary `Session::step`
keeps the frame and both outputs. A native embedder can provide explicit intent
for just one step:

```rust
use retroflux_sdk::{Execution, ExecutionPhase, StateContext};

let mode = session.av_info();
let mut checkpoint = vec![0; session.state_bytes_for(StateContext::Rollback)];
session.serialize_for(StateContext::Rollback, &mut checkpoint)?;
// After predicting input, restore the checkpoint, install corrected input on
// the host, then replay the corrected window one step at a time.
if session.av_info() != mode {
    return Err("cannot restore across AV modes; restart from a compatible boundary".into());
}
session.unserialize_for(StateContext::Rollback, &checkpoint)?;
session.step_in(&mut host, Execution {
    phase: ExecutionPhase::Replay,
    video: false,
    audio: false,
    ..Default::default()
})?;
```

The caller owns checkpoint selection, input history and resimulation. This is
not a transport or a multiplayer service.

**Keep AV mode fixed across the prediction window.** Speculation can still
reconfigure the host, even with video disabled. Restores cannot renegotiate
AV. If prediction ends in a different mode, stop before calling the decoder:
restoring the old mode would fail the session. `Checks::rollback` checks this
boundary. Don't promise rollback for routes that can cross it.

## What changes during a step

- `Retained` is the first execution. `Replay` replaces earlier execution with
  corrected inputs. `Speculative` means the host will discard the result by
  restoring a checkpoint. Neither replay nor speculation emits SDK messages
  or rumble. A speculative shutdown doesn't prevent restoring that checkpoint.
  Gate other one-shot effects in the core. Avoid irreversible external I/O.
- Audio and video are independent of the phase. Disabled submissions don't
  reach the sinks. A hidden frame invalidates repeat history. Keep advancing
  all guest state, including sound chips and graphics readback. Speculative
  execution can still produce the picture that the host wants to show.
- `throttle`, `target_sample_rate` and `netplay_client` are optional. A zero
  throttle rate has no fixed target; client zero is the host. `PERFORMANCE_LEVEL`
  is an optional static hint, not a requirement to use a specific backend.

The exporter asks for the execution phase, A/V mask, throttle and target rate,
plus the client index for deterministic cores. Missing phase information means
retained execution, **not** an inference from the A/V mask. RetroArch 1.22.2
[clears VIDEO for the null driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3110-L3148)
but still [counts frames to exit](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L5925-L5932).
When the phase command is unavailable and VIDEO is clear we keep forwarding
submissions for the host to discard, except hard-disabled audio. Hosts without
phase reporting cannot provide reliable replay effect suppression.

## Choose the guarantee, not just a buffer size

Use the same level in `Emulator::STATE_SUPPORT` and the port's
[`savestate_features` declaration](export-conformance.md#generate-retroarch-metadata).
A zero `state_bytes()` always means unsupported.

| `StateSupport` | Native contexts | Contract |
|---|---|---|
| `Basic` (default) | `Normal` | Ordinary snapshots only. Export signals incomplete frame-sensitive state. |
| `Serialized` | Also `SameInstance` and `SameBinary` | Complete snapshots when the host requests a temporary context. |
| `Deterministic` | Also `Rollback` | Corrected input replay across peers. Portable, pointer-free, big-endian integers on the wire. |

`STATE_PORTABILITY` defaults to `Portable`. Declare `SameEndian`, `SamePlatform`
or `SameSession` for restricted formats. The last excludes second-instance
snapshots and disables exported states if the host doesn't acknowledge the
restriction. Deterministic cores must be portable. The SDK uses fixed sizes,
not variable-size, delayed initialization or managed lifetime protocols.

For `SameSession`, generic `SaveState` capture **and** restore are unavailable:
those bytes cannot be persisted. Fresh-load `Checks::restore` and checkpoint
seek are unavailable too. Native `session.serialize` and `session.unserialize`
still support ordinary snapshots **within the same load**. The caller must
keep these raw bytes with their originating session. For a complete temporary
checkpoint use `SameInstance` with `Serialized` support instead.

Use the ordinary `serialize` and `unserialize` hooks if the same encoding
works everywhere. Override `serialize_for` and `unserialize_for` together for
context-specific encodings. The machine payload has exactly `state_bytes()`
bytes in every context. Include all machine-owned live memory and drive state;
control clocks and randomness. The SDK cannot infer missing data or convert
opaque bytes to network byte order. See the [working export fixture](../crates/retroflux-libretro-export/tests/execution.rs).

Normal saves leave SDK-managed persistent storage alone. For temporary states
the SDK appends battery RAM, RTC and active component saves in declaration
order, applying those bytes only after a successful machine restore. The
complete snapshot must fit 256 MiB. Use the same context, content, layouts,
firmware, options and compatible build when restoring. `state_bytes_for` is
zero for unavailable contexts. Do not feed temporary states to normal restore.

The [libretro ABI](../crates/retroflux-libretro-sys/libretro.h#L10013-L10043)
forbids growing `retro_serialize_size` after load. The exporter reserves the
largest layout throughout the load. For loads with temporary states it adds
a versioned header identifying the context, machine size and storage layout.
Ordinary captures zero-fill unused space. The exporter rejects a mismatched
header before calling the core. Native snapshots don't have this wrapper.
The 256 MiB export limit includes the header; if it won't fit, only ordinary
states are available. Ordinary-only exports retain the raw machine format.
Older unpadded machine states are accepted only as ordinary saves, unless
indistinguishable from a truncated header for this layout. Untagged
padded snapshots from the initial experimental format are ambiguous and
must be regenerated.

### RetroArch compatibility

RetroArch 1.22.2 [normally requires Serialized for rewind and Deterministic
for runahead](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_info.c#L2831-L2876).
Eligibility does not tell you which context it actually requests:

- [Rewind capture](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_save.c#L425-L469)
  and [restore](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_save.c#L877)
  use [ordinary states](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3149-L3179).
  They rewind the machine but leave SDK-managed storage at its newer values.
  Don't promise frame-exact rewind if gameplay depends on those bytes.
- RetroArch [requests special contexts](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7958-L8017)
  for netplay checkpoints, but can also [forward an ordinary loaded state](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/network/netplay/netplay_frontend.c#L7799-L7840).
  Loading disk saves during netplay is unsupported: the exporter rejects
  those bytes as rollback states instead of restoring padding into saves.

Before advertising deterministic support, run the native
[corrected-input check](conformance.md#replay-corrected-inputs) on meaningful
routes and verify the packaged export with real peers. The ordinary Lab
export check doesn't request special states or prove network interoperability.
