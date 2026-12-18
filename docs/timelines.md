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
EOF for full validation. See the [banked seek test](../crates/retroflux-seek/src/tests.rs)
for a working Rust integration. Captures can contain private memory bytes;
keep them local.
