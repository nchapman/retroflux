# Execution coverage from timeline captures

Which routes reach places the others miss? Pass `retroflux.timeline.v1` JSONL
captures in priority order, with the routes you most want to keep first:

```sh
lab=target/debug/retroflux-lab
"$lab" coverage boot.jsonl transfer.jsonl replay.jsonl > coverage.json
jq '.files[] | {file, novel}' coverage.json
jq '. as $r | .selected[] | $r.files[.].file' coverage.json
```

This is offline analysis. It doesn't open a core, run a game or change a suite.
All files must agree exactly on `stream`, `domain` and `clock`. Use a domain
that identifies the content, machine configuration and mapping layout. The
command compares the supplied identities; it can't verify the producer's
claims. Request IDs and capture lengths can differ.

## Does this show which registers a game used?

For [timelines](timelines.md#capture-contract) with bus records, name the
logical space and addresses to inspect. For example, if the producer labels
Game Boy CPU accesses `cpu`, check the I/O page and interrupt enable byte:

```sh
"$lab" coverage --io-space cpu --io-range 0xff00-0xff7f --io-range 0xffff \
  boot.jsonl transfer.jsonl > io.json
jq '.files[] | {file, registers}' io.json
jq '.io.registers[] | select(.writes.count > 0)' io.json
```

Use one exact, case-sensitive timeline space and one or more disjoint
`--io-range` arguments. Each takes a single address or inclusive `START-END`
(decimal or `0x` hexadecimal, unsigned 64-bit). At most 4,096 addresses can
be requested in total. Lab doesn't infer a register map or hardware model.
Identify the model in the domain and analyze reference and candidate captures
in separate invocations. This doesn't replay suites or read the separate
[Game Boy CPU trace format](traces.md#trace-a-gameplay-recording).

Only with these options, `files[].registers` lists observations per input and
`io.registers` combines **all** inputs, including repeated files. `io.space`
and `io.ranges` record the scope, with sorted `[start,end]` pairs. Rows are
sorted by logical `address` regardless of physical mapping. Only `bus` reads
and writes count, not fetches, execution metadata or hardware events. Each
row has separate `reads` and `writes` objects. For example, reads of `0x81`
and `0x01` give:

```json
{"address":65280,"reads":{"count":2,"seen_zero":254,"seen_one":129},"writes":{"count":0,"seen_zero":0,"seen_one":0}}
```

`count` counts accesses, including repeats. Each mask sets a bit if that
bit was observed with the indicated value at least once. Here bit 7 was
seen both ways; bit 0 was only seen set. Zero counts have both masks clear.
Addresses with neither access are omitted; no matches give `[]`. Missing
observations mean **unknown**, not that the machine never accessed a register.

A write to a DMA control register doesn't prove it was accepted or that a
transfer completed. Look for independent completion events or check outputs.
The masks preserve neither order nor combinations of bits. `novel`, `union`
and `selected` still use only the four categories below: a route with unique
register observations can be absent from `selected`.

## Replay frozen routes

In a GB, GBA, NES or SNES checkout, run the port's register probe with
verified [Lab workload inputs](projects.md#export-inputs-for-a-native-benchmark).
This replays the complete private acceptance group, without a reference core
or decision service. It doesn't analyze timeline files.

```sh
umask 077
mkdir -p target
mise run coverage:registers > target/acceptance-registers.json
# Game Boy only:
mise run coverage:registers -- --group compatibility > target/compatibility-registers.json
```

Lab verifies the frozen inputs and pipes them to an instrumented native
candidate. The probes fold byte observations during replay, without writing
full bus traces. Each port has its own schema, address mapping and scope:

| Port | Reported register windows |
| --- | --- |
| GB/CGB | `0xff00–0xff7f` and `0xffff` |
| GBA | `0x04000000–0x040003ff` (aligned byte lanes) |
| NES | `0x2000–0x2007` (including mirrors), `0x4000–0x4017` |
| SNES | `0x2100–0x21ff`, `0x4016–0x4017`, `0x4200–0x421f`, `0x4300–0x437f` (bank mirrors folded) |

See `docs/registers.md` in GB and `docs/quality.md` in the other ports for
DMA and fast-path rules. Keep reports
private. Compare observations within the same hardware model and settings.
Missing addresses are unknown, not evidence of device inactivity. This
doesn't observe the reference, establish transfer completion, or replace
`suite run`.

## Collect register evidence in a diagnostic build

Use `retroflux_trace::registers` for the byte counters and sorted JSON rows.
Keep capture hooks, address filtering, mirror folding and byte-lane selection
in the port. The collector stores one row per distinct address, so restrict
observations to the intended windows before calling it. Use `Rows<u16>` for
GB, `Rows<u32>` for GBA, NES and SNES, or `Rows<u64>` for Lab timelines.

```rust
use retroflux_trace::registers::{self, Rows};

let mut route = Rows::<u16>::new();
registers::read(&mut route, 0xff00, 0x81);
registers::read(&mut route, 0xff00, 0x01);
let mut total = Rows::new();
registers::merge(&mut total, &route);
let rows = registers::report(&total);
assert_eq!(rows[0]["reads"]["count"], 2);
```

Use `registers::write` for writes. Merge each route once per replay into a
matching scope. The merge adds counts and unions masks without consuming the
route. Counts saturate at `u64::MAX`. `report` returns just the JSON array;
the caller supplies the report schema, scope and route identities.

For synchronous bus hooks without a rows argument, GBA, NES and SNES each
keep their own thread-local [`registers::Capture`](../crates/retroflux-trace/src/registers.rs).
Call `run` around one machine's replay and send selected bytes to that
instance's `read` and `write`. Calls outside the scope are ignored. Don't
nest runs on the same instance. Unwinding clears the capture; on a returned
error discard the rows. Check `active()` before using any shortcut that
would skip accesses the report promises to count.

## Read the report

Success writes one compact JSON object with `schema` set to
`retroflux.execution-coverage.v1`, the shared `stream`, `domain` and `clock`,
`files` in argument order, four `union` counts and a `selected` array.
Each file entry includes its `file` path, `request_id` and these observations:

- `physical_fetches` counts distinct `(region, offset)` pairs provided at
  fetch time. Two logical aliases count once. Two banks at the same logical
  address count separately if their physical locations differ.
- `unmapped_fetches` counts distinct `(space, address)` pairs **only** for
  fetches without a physical location. No mapping is inferred, even if the
  same address maps elsewhere in the capture. This is not a count of extra
  physical locations. Reads and writes don't count as fetches.
- `hardware_events` lists distinct `[component, event]` pairs. Different
  field values don't create new events.
- `points` lists explicit `[component, point]` pairs emitted by the producer,
  separate from hardware events even when the names match. `components` lists
  the names seen in either list, not actors observed only in execution or
  rate metadata. All three lists are sorted.

`novel` gives counts for the four coverage categories above, relative to the
union of **all earlier files**. For example, if the second capture fetches
100 unique physical locations and 80 were in the first, its `physical_fetches`
is 100 and `novel.physical_fetches` is 20. `union` counts each distinct key
once across the entire input, regardless of order.

`selected` contains zero-based file indices that added at least one key in
any category. For example, `[0,1]` skips a third file covered by the first two
together. This preserves the measured union but isn't necessarily the smallest
subset. Reordering can change the suggestion. **This is not an acceptance
check.** Equal keys can hide differences in timing, sequence, values or
outputs. Keep independent correctness tests and review routes before dropping
any. There's no denominator for unobserved code or hardware behavior.

## Limits and errors

The command accepts 1–256 regular files (UTF-8 paths up to 4096 bytes), up to
512 MiB combined. Timeline reader limits apply to each capture. Across the
batch it accepts at most 500,000 distinct fetch keys (both kinds combined)
and 8,192 hardware-event and point pairs summed after deduplication **within
each file**. With register reporting, the sum of per-file register rows
is limited to 8,192. The output limit is 4 MiB. Over-limit data isn't sampled or
truncated. Invalid inputs, including incomplete or out-of-order timelines,
produce a diagnostic on stderr and exit 2 without a partial JSON report.
Exit 0 means analysis succeeded, even if no input added coverage.
