# Hardware timelines and capture-time mappings

Keep the interfaces independent. Use libretro for playback and compatibility,
[compare](native-comparison.md) for trusted native differential tests,
`InspectMemory` for side-effect-free queries and `ObservedEmulator` for a
specific instrumented step. None of these requires a new libretro callback.

## Ask about a capture

```sh
retroflux-lab timeline --reference left.jsonl --candidate right.jsonl
retroflux-lab timeline --reference left.jsonl --at 184320 --before 200 --component timer --limit 16
retroflux-lab coverage left.jsonl next-route.jsonl
```

`timeline` returns one `retroflux.timeline-report.v1` object. Exit 0 means a
single observation or matching streams, 1 a difference and 2 blocked. Paired
captures must share stream, domain, clock and count. Lab compares **all**
records in order, including physical mappings and coverage points. The
one-based `first_difference` and both `difference` records are independent
of display filters. Both tails are checked, even after a difference.

`--at` ends the query at an inclusive tick (default: each side's first
mismatching record or last event). `--before` sets the inclusive lookback
in ticks. `--component` matches a hardware or point component or a bus space.
`history` retains the last `--limit` matching records per side (1–64, default
8). Equal ticks retain capture order. This is a correlation tool: an earlier
event is not necessarily the cause of a later one.

[Case investigation](investigate.md) accepts timelines from both trusted
adapters. Use `--output-dir` to retain them for `timeline` and
[coverage](execution-coverage.md). Echo the `request_id` and emit exactly
`event_count` records in the requested frame window. In `execution`, read
`difference` for the complete differing records and each side's `window`
for writes through the divergent frame. A logical `--address` matches across
spaces; check `space` in the record. The preceding fetch can also be on
another bus. Unlike the legacy byte-bus protocol, comparison includes the
mapping itself. A timeline match does not override a replay failure.

## Capture contract

One UTF-8 JSON object per line, at most 2048 bytes including the required
newline. For example:

```jsonl
{"schema":"retroflux.timeline.v1","stream":"main-v1","clock":"master_ticks","domain":"fixture-v1","request_id":"example","count":4}
{"frame":1,"ticks":8,"event":{"type":"hardware","component":"timer","event":"overflow","fields":{"counter":0}}}
{"frame":1,"ticks":8,"event":{"type":"point","component":"dma","point":"blocked"}}
{"frame":1,"ticks":9,"event":{"type":"bus","space":"cpu","kind":"fetch","address":65536,"value":15,"location":{"region":"rom","offset":8192}}}
{"frame":1,"ticks":12,"event":{"type":"bus","space":"cpu","kind":"write","address":70000,"value":42,"location":{"region":"system","offset":4096}}}
```

- `stream` identifies the observation contract, including clock origin,
  component semantics and sampling rules. `clock` names its unit. `domain`
  identifies compatible content, machine configuration and physical layout;
  use a stable digest for real machines. Lab checks equality, not provenance.
  `request_id` distinguishes captures and is not compared. `count` is the
  number of following records (1–1,000,000 offline; case budgets are smaller).
- One-based `frame` (u32) and `ticks` (u64) never decrease. Convert component
  clocks to a shared scale before capture. Component, event and other labels
  are nonblank strings up to 128 bytes without control characters. Hardware
  fields are at most 16 named signed 64-bit integers. `point` names an
  implementation-defined coverage point, not a count.
- Bus `kind` is `fetch`, `read` or `write`. `address` and `offset` are u64,
  `value` is u8. Resolve the actual physical byte **at the access**, before
  any bank switch caused by the access. Omit `location` when unknown. Do not
  infer it from a later snapshot, attempted control write or logical range.

## Explicit activity and storage effects

Producers must use a distinct stream name for the extended event vocabulary.
The v1 schema alone does not guarantee only bus, hardware and point records;
older readers reject unknown events. The common timeline scale never changes.
A `rate` event marks a component clock change at this boundary (positive
integer numerator and denominator in Hz). Integrate elapsed intervals at
their own rates, not the final rate. See [emulated time](time.md#track-emulated-time).

```jsonl
{"frame":1,"ticks":8,"event":{"type":"rate","component":"dsp","hz_numerator":1000000,"hz_denominator":3}}
{"frame":1,"ticks":9,"event":{"type":"execution","component":"cpu","activity":17,"action":{"kind":"begin","space":"code","pc":32}}}
{"frame":1,"ticks":10,"event":{"type":"execution","component":"cpu","activity":17,"action":{"kind":"write","space":"data","address":20,"value":5,"outcome":"blocked"}}}
{"frame":1,"ticks":10,"event":{"type":"execution","component":"dma","activity":17,"action":{"kind":"mutation","location":{"region":"shared","offset":2},"before":0,"after":5}}}
{"frame":1,"ticks":11,"event":{"type":"execution","component":"cpu","activity":17,"action":{"kind":"retire","bytes":[31,88]}}}
```

Use `--component cpu --activity 17` with `timeline` to see the CPU activity
but not the unrelated DMA transfer. IDs are unique per component within
the stream; keep them stable across compared runs. Windows may start or end
mid-operation. The reader validates shape, not hardware truth or pairing.
An instruction may supply 1–128 captured bytes at retirement or omit them.
Disassemble only captured bytes with known processor context. Don't guess
the mode or use a live bus read to fill gaps. Static control flow isn't a
taken branch.

`write` reports disposition (accepted, blocked, redirected, deferred or
unknown), not storage. A `mutation` requires distinct observed bytes at the
actual physical location. Publish only known links. For physical targets
the case window reports `last_mutation` separately from bus-write attempts;
neither indicates the cause of a divergence. Emit normal bus fetch/write
records or explicit points for bus statistics and coverage, which do not
count execution or rate metadata a second time.

### Emit execution records from a native step

Run the [two-actor example](../crates/retroflux-test-host/examples/actors.rs):

```sh
cargo run --locked -qp retroflux-test-host --example actors > actors.jsonl
retroflux-lab timeline --reference actors.jsonl --component cpu --activity 1
```

Allocate an ID when the actor starts work. Retain it across yields until
retirement, including any known storage effects. Don't reuse it after reset.
Assign independent activity to autonomous devices even if their local ID
happens to match. Emit the rate change at the switch on the common clock.
Drop the activity filter to see rate and hardware events.

## Physical byte watch

For a single byte rather than a timeline, use `retroflux_trace::watch::Watch`
with `NativeSession::step_observed`. Start a new watch at power-on, call
`begin_frame` once per observed step, and report each committed store with
`store(location, logical_address, instruction_pc, before, after)`. Read the
bytes from backing storage, not a side-effecting bus. Capture the bank at
access time. Use `None` for unproven instruction PCs, including interrupt
stack writes. A fetch alone does not identify the writer.

`report()` keeps the last store **and** the last actual change in constant
space. A same-value store updates only the former. Null means unobserved;
it cannot rule out writes from other devices or before capture. Discard
partial evidence on failure. Report the adapter scope, route identity and
final byte alongside the report. This is neither a parity verdict nor a
claim to have found the cause of a divergence.

The GB pilot covers CPU WRAM stores including echoes and selected banks;
NES covers CPU internal RAM including mirrors. Both take one [verified
workload](native-workloads.md) on stdin and a physical offset and inclusive
step limit. For example, from a configured port checkout with one route
selected by Lab, pipe its JSON directly into the matching command:

```sh
# GB
mise exec -- cargo run --release --locked --features trace --example watch -- 0 120
# NES
mise exec -- cargo run --release --locked --features watch --example watch -- 0 120
```

A [seek](seeking.md) verifies machine observations, not the history of a
watch. Observing just the last step can miss an earlier change or restart
the store index. For several increasing limits on one byte, keep observing
from power-on and take a report at each limit. Don't reuse that watch
after restoring a checkpoint or changing targets.

Compare the full prefix and a one-step window with the ROM-free probes:

```sh
# GB
cargo test --locked --features trace --example watch repeated_queries
# NES
cargo test --locked --features watch --example watch repeated_queries
```

## Native integration

Implement `retroflux_sdk::ObservedEmulator<O>` for your machine alongside
`Emulator`, typically with `O: retroflux_trace::timeline::Sink`. Share the
step implementation between `run_frame` and `run_observed`; only the latter
receives the borrowed observer. At an access, for a machine implementing
`InspectMemory`, the emission can look like:

```rust
let logical = LogicalAddress { space: "cpu", address };
let location = self.resolve(logical).map(Physical::from);
sink.observe(&Record {
    frame, ticks,
    event: Event::Bus {
        space: "cpu".into(), kind: Kind::Fetch, address, value, location,
    },
})?;
```

Call `NativeSession::step_observed` with the ordinary host and a sink, or
[seek to an observed window](seeking.md). `timeline::Writer::new(output,
&header)` supplies a streaming sink for a known event budget. Publish only
after the step or seek **and** `writer.finish()` succeed. If the count is
unknown, collect a bounded window first. Consume `timeline::Reader` through
EOF for full validation. See the [banked seek test](../crates/retroflux-test-host/src/seek/tests.rs)
for a working Rust integration. Captures can contain private memory bytes;
keep them local.
