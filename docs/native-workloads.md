# Read frozen inputs in a native core tool

Pipe a trusted [Lab workload v1 export](projects.md#export-inputs-for-a-native-benchmark)
directly to the tool. For firmware, single-pad input, intact ZIP sets and
path-backed CHDs use [v2](projects.md#opt-in-to-native-workload-v2) instead. **Keep the JSON private.** It names absolute local
files. Report routes by `suite` and `id`, never by path or archive member.
Lab verifies the private locks; `retroflux_test_host::workload` checks the
selection and rechecks the inputs on disk. It doesn't authenticate arbitrary
JSON, sandbox file access or prevent concurrent edits. Use stable local files.

## Check the selection

For a cartridge-based core with default options, read the selection once:

```rust
use retroflux_sdk::CoreError;
use retroflux_test_host::workload::{self, Limits, Route};

fn selection() -> Result<Vec<Route>, CoreError> {
    let limits = Limits {
        max_json: 256 * 1024,
        max_file: 64 * 1024 * 1024,
        max_content: 32 * 1024 * 1024,
        max_frames: 500_000,
    };
    workload::read(std::io::stdin().lock(), env!("CARGO_PKG_NAME"), limits)
}
```

Set budgets for your port: JSON bytes, bytes per on-disk file (including
archives and recordings), bytes per cartridge after expansion, and total
recorded steps. `read` preserves export order and rejects empty selections,
duplicate suite/case pairs, missing cartridge paths (including no-content
cases) and candidate overrides. For a tool that actually applies overrides,
use `read_with_options(input, project, limits, |route| ...)` instead. Accept
only supported `route.candidate_options` and apply them when constructing
the candidate. `reference_options` describe the reference only.

A benchmark can consume a filtered selection. For a [full register report](execution-coverage.md#replay-frozen-routes),
check the exact public roster **before** opening any route. Supply each
suite's name, mode and public plan JSON. For example:

```rust
let routes = selection()?;
let plans = [("base", "normal", include_str!("../suites/base.json"))];
workload::require_complete(&routes, "acceptance", &plans, 100_000)?;
```

For multiple supported groups, use `routes[0].group.as_str()` to select a
known roster and group step budget. Reject unsupported groups. The check
also rejects mixed groups, wrong modes and missing or extra cases.

## Open one route at a time

For a native example, add `retroflux-archive` as a dev-dependency at the
same Git revision as the SDK. If the **same package** already depends on
the loader for parity tests, use its identical re-export
`retroflux_libretro::read_archive_member_exact` instead. Neither
`retroflux-test-host` nor the SDK pulls in a decoder. For paired builds,
the base manifest must also provide the crate named by the current example.

```rust
for route in &routes {
    let (rom, frames) = route.load_member(retroflux_archive::read_archive_member_exact)?;
    // Pass &rom and &frames to the native runner before loading the next route.
}
```

The archive resolver belongs to the caller. It must safely select exactly one
member and bound decompression **before** returning `(String, Vec<u8>)`.
The resolver receives the path, exact verified name and expanded byte limit.
Don't repeat extension selection or guess by hash. Raw cartridges bypass
the resolver. The host checks the
member name, size and cartridge identity, verifies the recording against
that cartridge and compares its encoding, logical checksum and frame count
to the export. The port still checks the actual machine mode.

`load_member` returns all `retroflux_recording::Frame` values in order, including
all four players and both analog sticks. Load before timing. For streaming,
`route.open_member(resolver)?` returns `(Vec<u8>, retroflux_recording::Replay)`
positioned at the first step instead. Neither method runs a core.
