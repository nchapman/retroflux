# Start an emulator workspace

On Unix, run Lab from the **parent** of the new repository, outside the
Retroflux checkout. For example, with `retroflux-lab` on `PATH`:

```sh
retroflux-lab new my-port --system "Demo System" --reference upstream
cd my-port
```

`NAME` is one new directory and Cargo package name, not a path. Start with
a lowercase ASCII letter; use lowercase letters, digits and single hyphens
between words (64 characters maximum). Lab refuses existing destinations,
including empty directories and symlinks. Start both option values with an
ASCII letter or digit and use letters, digits, `.`, `_` or `-`. `--system`
also accepts spaces and parentheses and defaults to `NAME`. `--reference`
fills in a commented example, not a trust decision.

Lab writes embedded files only. It does not initialize Git, run tools, fetch
dependencies or load a core. Start with the generated `AGENTS.md` for the
porting loop and acceptance criteria. Review the README and `mise.toml`, then
install the prerequisites and check the workspace:

```sh
mise trust
mise install
mise tasks
mise run check
mise run build:export
```

The first build needs the pinned public SDK revision and Cargo dependencies
online or cached. Keep the generated `Cargo.lock`. `check` tests a synthetic
Pulse-style bar and tone. `build:export` builds the locked workspace in
release mode, including the libretro candidate under `target/release/`.
`src/machine.rs` owns the machine, `src/lib.rs` adapts it to the SDK and
`libretro/` exports it. No system has been emulated yet.
The starter notice does not choose an emulator license.

A [play profile](pgo.md) is optional. Once you have frozen suites and trusted
local paths, use `mise run pgo:record` and `mise run pgo:check`. Set
`RETROFLUX_PGO=1` on `mise run build:export`, `mise run verify` or
`mise run bench:suite` to use the profile for that export. These PGO
commands need Python 3.12+ and `rustup component add llvm-tools`; ordinary
exports don't. Native benchmarks aren't built from the libretro profile.

`mise run lab -- suite list` starts empty. On first use the task builds Lab
from the same public Git revision as the SDK with `cargo install --locked`.
Ports sharing a revision reuse the release in the user cache, including
offline. Treat the user cache as executable code; never restore it from an
untrusted source. No sibling checkout or global installation is required after
scaffolding. Set `RETROFLUX_LAB` only to override this with a trusted binary.

CI runs both build checks and reports native test coverage. The generated
[quality guide](../templates/emulator/docs/quality.md) covers the local audit
and paired benchmark. Run `mise run bench:native` for one [native SDK trial](native-bench.md)
or `mise run bench:compare -- HEAD --pairs 4` for a [revision comparison](bench-compare.md).
Replace the synthetic probe when replacing the machine. The starter has no
cartridge loader; add [validated workloads](native-workloads.md) with it.
The quality guide also shows how to produce a synthetic [frame profile](profiling.md)
with separate timing and instrumentation builds. The starter's `profile`
feature is opt-in and is not enabled for release exports. Both `bench:compare` and
`profile` use the pinned Lab’s embedded drivers. Use a Git checkout with `Cargo.lock`
committed; `new` doesn’t create a Git repository.

The starter tests an exact one-byte [snapshot](state-codecs.md) and rejects
out-of-range positions. Its optional `diagnostics` feature demonstrates
[physical write observation](timelines.md#physical-byte-watch) without a
trace dependency in the normal export. `mise run test` exercises the feature.
When adding a CPU, follow [Write a CPU](authoring-patterns.md#write-a-cpu).
The synthetic starter has no CPU. Add `retroflux-cpu` alongside
`retroflux-core` in the workspace dependencies, using the same Git source
and revision, then `retroflux-cpu.workspace = true` in the machine crate.
Update the SDK and Lab pins together. Refresh the lockfile and run the
checks again. Keep recording support out of normal dependencies.

Add other [optional building blocks](authoring-patterns.md) the same way.
For disc media, use [`retroflux-disc` with the SDK's open handle](../CORE_SDK.md#mount-a-disc-image).
For ordered background work, use [`retroflux-worker`](authoring-patterns.md#lend-work-to-a-thread).
Neither requires a CPU toolkit dependency.

A [recompiler](recompiler.md) comes after a working interpreter, if one is
needed at all. Add `retroflux-recompiler` from the same source and revision as
`retroflux-cpu`.

When adding hardware, keep address mapping and register access rules local;
use [shared register counters](execution-coverage.md) for reporting.
Once `retroflux.toml` declares suites, it also
runs `mise run doctor:public` with the pinned Lab to check **all** public
plans and pin manifests. With no suites, CI marks that step skipped; running
it directly still fails. [Public doctor](doctor.md) checks neither private
artifacts nor candidate parity.

Follow the generated plan and
[port verification guide](port-verification.md) to prepare one reviewed route.
See [project configuration](projects.md) for the manifest and private paths.
Copy `retroflux.local.example.toml` to `retroflux.local.toml`, edit the paths
and enable the commented tables only when the reference digest and suite
files are ready. Keep private files outside source control. Only authorize
trusted cores: running a suite executes native code.

```sh
mise run doctor:public
mise run build:export
mise run doctor
mise run verify
```

After establishing parity, `mise run bench:suite -- --suite NAME --trials 3`
builds and times a single frozen suite on the candidate export. The pinned
Lab does not perform a correctness check during this timing.

`doctor`, `verify` and `bench:suite` explicitly pass `--local retroflux.local.toml` to Lab.
`doctor` runs `doctor --group acceptance` to check readiness without loading
cores. `verify` rebuilds the release candidate and replays all frozen
acceptance suites. Neither task is part of `check` or CI.

## Verify the scaffold before a Retroflux release

On Unix, `mise run test` (also part of `mise run check`) generates a temporary
workspace and replaces the Git dependencies with crates from this checkout.
The public pin still uses the previous `Emulator::load` signature. The checkout
test also substitutes the matching [SDK hooks](../templates/sdk/checkout.rs.in).
When the new SDK is public, pin it, inline those hooks in the starter and
remove the substitution. The published-pin check uses unmodified output.

The checkout test runs Cargo offline to catch SDK drift: check formatting, generate a lockfile,
run Clippy on all targets and features with warnings denied, build docs with
warnings and missing documentation denied, then build and test the workspace
and verify both debug and release libretro libraries exist. It also checks
that ordinary exports ignore profiles and that an opted-in export finds the
SDK tool and falls back to a plain build without a profile. The checkout's
Lab also [exercises the release export](export-conformance.md) and generates
RetroArch metadata from `libretro/core-info.toml` in both cases. The published-pin
check runs these commands again using the starter's own Lab launcher.

Before release, run the same checks from the **Retroflux checkout** with the
generated manifest unchanged, so Cargo uses the published Git revision.
This also exercises the generated Lab launcher against an empty project, a
temporary public plan and a changed plan that no longer matches its pin:

```sh
mise run scaffold:check
```

This opt-in task may install the pinned Lab in the user cache and need
network access. With the revision and dependencies cached, use
`CARGO_NET_OFFLINE=true mise run scaffold:check`. Both checks run
Cargo directly, without trusting the generated `mise.toml`, and remove the
temporary workspace afterward.
