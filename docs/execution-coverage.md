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

Not automatically. A timeline producer can emit a named event or point
for a register access, but this report doesn't aggregate bus reads, writes
or bit values. For Game Boy, [capture a bus trace](traces.md#trace-a-gameplay-recording)
and use `inspect-trace` to check a particular CPU address in the captured
interval. An absent access says nothing about the rest of the recording.
[Suite-wide register coverage](../PLAN.md#future-work-register-coverage)
is future work.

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
each file**. The output limit is 4 MiB. Over-limit data isn't sampled or
truncated. Invalid inputs, including incomplete or out-of-order timelines,
produce a diagnostic on stderr and exit 2 without a partial JSON report.
Exit 0 means analysis succeeded, even if no input added coverage.
