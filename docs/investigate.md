# Investigate one frozen case

On Unix, use the [project](projects.md) and trusted local file you use for
`suite run`. No need to locate recordings or parse a human diff:

```sh
retroflux-lab --local retroflux.local.toml investigate --case intro
retroflux-lab --local retroflux.local.toml investigate --case intro --suite base \
  --lookback 4 --events 150000 --history 8 --output-dir private-capture
```

Lab resolves a unique frozen case (acceptance first), checks the ordinary
pins and runs reference **against candidate** on all selected channels. Live
suites are ineligible. The command never freezes, edits pins or builds cores.
No trace code runs during normal replay. To compare existing SM83 files
without a project use [offline investigation](traces.md#investigate-a-divergence).

## Read the result

Stdout is one `retroflux.case-investigation.v1` JSON object. Inspect `status`:

- `matched` (0): replay passed; adapters weren't invoked.
- `different` (1): replay failed. `replay.frame` is the first differing
  boundary. `replay.differences[]` lists channels at that boundary; a memory
  byte difference includes zero-based `offset`, `reference` and `candidate`.
  Size-only differences have no byte. These fields also appear on failed
  `suite run --json` case rows. Core hashes and lock checksum identify the run.
- `blocked` (2): inspect `error` or `replay.details`. If a configured capture
  failed, the replay failure remains in `replay`; don't count it as a pass.

`execution` is diagnostic, **not a second verdict**. Without adapters or at
boundary zero it is `unavailable` on failure. Otherwise compare:

1. `execution.first_difference` (one-based or null), `changed_fields` and
   each side's `history`, `last_fetch`, `last_write`, `fetch_before_write`
   describe the first raw difference **within the window**, or the end on a
   match. `--history` retains 0–64 preceding events (default 4). Locations
   annotate accesses; only frame, ticks, operation, address and byte compare.
2. Each side's `window` tracks target writes independently, **even after**
   that difference, up to and including the failing step or end of capture,
   whichever comes first. Check `last_captured_frame`: reaching a frame does
   not imply finishing it. A write is a bus attempt, not proof of committed
   memory. A preceding fetch isn't necessarily the responsible instruction.
3. The default `target` is the first changed memory byte. Override with
   `--address` (logical) or `--system-offset` (physical), decimal or hex.
   Neither filters the comparison. Unmapped writes cannot match a physical
   target; zero observed writes doesn't establish that memory was unchanged.
   Check `execution.next` for a suggested follow-up. Increase `--events`
   (default 100000, max 250000) or adjust `--lookback` (default two steps)
   to move the window. Retain both validated streams with `--output-dir`
   (new directory only, files `reference` and `candidate`). Otherwise Lab
   discards them. Treat reports and captures as private.

## Implement a capture adapter

Only **explicit** `--local` authorizes executables. Add both of these to the
existing `[paths]` table, never the shared project:

```toml
reference_adapter = "/trusted/reference-capture"
candidate_adapter = "/trusted/candidate-capture"
```

As with cores, relative paths resolve from the project root. Review binaries,
launchers and the project before running. These are native programs, **not
sandboxed**. Lab runs each without arguments, suppresses stderr and limits
stdout to 2048 bytes times (event count + 1). The 60-second deadline applies
per adapter; Lab kills the direct child on timeout. Adapters must manage
any descendants themselves. Exit nonzero if the requested run isn't supported.

Stdin is a single JSON object through EOF:

- `schema` = `retroflux.capture.v1`, `request_id` (opaque digest to echo),
  `side` (`reference` or `candidate`), `mode` (project-defined), `case`.
- `core` (absolute path), `core_blake3`, `options` (requested assignments),
  `content` (absolute path or null), `content_id` (recording content identity),
  `recording` (absolute path), `recording_checksum`, `frames` (total steps).
- `first_frame`, `divergent_frame` (one-based), `event_count`. Replay from
  reset with the same inputs and settings, discarding accesses before
  `first_frame`. Emit exactly the requested budget; don't pad short traces.

Use a trusted instrumented build corresponding to the side. Don't execute
project-supplied strings or interpolate them into shell commands. Lab cannot
prove which code or settings an adapter actually used.

Portable stdout is UTF-8 JSON Lines, no banners. Example for a two-event
budget (replace the request ID):

```jsonl
{"schema":"retroflux.bus.v1","request_id":"...","stream":"main.cpu","clock":"master_ticks"}
{"frame":1,"ticks":0,"kind":"fetch","address":1048576,"value":12}
{"frame":1,"ticks":8,"kind":"write","address":70000,"value":42,"region":"system","offset":7}
```

Each line including newline is at most 512 bytes. Agree on nonempty stream
and clock names, origin and access semantics on both sides. Frames (u32)
within the requested recording window and ticks (u64) must never decrease.
Use `fetch`, `read` or `write`, u64 logical addresses and u8 values. Only
include `region` (`system`, `vram`, `save`, `rtc`) and u64 `offset` together
when mapped at access time. Lab checks both complete streams including data
after the first difference. No CPU-specific plugin is required.

For mixed hardware events, banked mappings, multiple bus spaces and coverage
points, emit a [timeline](timelines.md) instead. Its count includes every
record, not only accesses. Both adapters must use the same format.

## Historical cross-check

The optional [Game Boy bridge](../tools/gb-investigate/README.md) emits
existing recording-driven SM83 bus files instead of JSON Lines. Lab checks
cartridge, recording checksum, frame range, event budget and agreement on
model. Switched CGB WRAM lacks bank metadata in this format; use logical
addresses there. The bridge uses separate trace builds, not the replay cores.

With isolated builds of `retroflux-gb` and the original DMG compatibility
plan, pins and lock, `investigate --case prehistorik-man` gave:

| Revision | Frozen replay | Execution evidence |
| --- | --- | --- |
| `a668834` | Step 1222, system offset `0x1fbc`: `0xf0` vs `0xf1` | From step 1220, the third write to that byte on each side at `0xdfbc` carried the same differing values at step 1222. |
| `c751bc7` | All 2576 steps matched | No capture requested. |

The first raw difference was event 135, well before the differing writes.
A separate capture from the fixed revision had that early difference too.
It would be wrong to label event 135 the cause of this regression.

Three additional checks used the same inputs without editing the frozen suite:

- [Minimization](minimize.md) with eight trial comparisons reduced 2576 steps
  to 1222 and independently reproduced the same first difference. This is a
  shorter reproducer, not a claim of a globally minimal input.
- [Native comparison](native-comparison.md) of the two archived revisions
  built against the local SDK (no libretro) also differed at step 1222, byte
  `0x1fbc`, with video, audio and AV equal. Fixed against fixed matched all
  2576 steps; that's self-consistency, not an independent oracle.
- [Seeking](seeking.md) in the fixed native build indexed the full replay
  once with 21 checkpoints spaced 120 steps apart. Querying step 1222 skipped
  1200 steps and replayed 22; querying 2576 skipped 2520 and replayed 56.
  These are work counts, not elapsed-time speedups. The existing GB bridge
  emits bus traces, not hardware timelines; timeline and coverage tests use
  independent synthetic captures.
