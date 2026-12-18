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
dependencies or load a core. Start with the generated `AGENTS.md` for the porting loop and
acceptance criteria. Review the README and `mise.toml`,
then install the prerequisites and check the workspace:

```sh
mise trust
mise install
mise run check
```

The first build needs the pinned public SDK revision and Cargo dependencies
online or cached. Keep the generated `Cargo.lock`. The checks and CI use only
a synthetic Pulse-style bar and tone. `src/machine.rs` owns the machine,
`src/lib.rs` adapts it to the SDK and `libretro/` exports it. No system has
been emulated yet. The starter notice does not choose an emulator license.

`retroflux-lab suite list` starts empty. Follow the generated plan and
[port verification guide](port-verification.md) to prepare one reviewed route.
See [project configuration](projects.md) for the manifest and private paths.
Copy `retroflux.local.example.toml` to `retroflux.local.toml`, edit the paths
and enable the commented tables only when the reference digest and suite
files are ready. Keep private files outside source control. Only authorize
trusted cores: running a suite executes native code.

```sh
retroflux-lab --local retroflux.local.toml doctor
retroflux-lab --local retroflux.local.toml suite list
retroflux-lab --local retroflux.local.toml suite run
```

## Verify the scaffold before a Retroflux release

On Unix, `mise run test` (also part of `mise run check`) generates a temporary
workspace and replaces the Git dependencies with crates from this checkout.
It runs Cargo offline to catch SDK drift: check formatting, generate a lockfile,
run Clippy on all targets and features with warnings denied, build docs with
warnings and missing documentation denied, then build and test the workspace
and verify the libretro library exists.

Before release, run the same checks from the **Retroflux checkout** with the
generated manifest unchanged, so Cargo uses the published Git revision:

```sh
mise run scaffold:check
```

This opt-in task may need network access. With the revision and dependencies
cached, use `CARGO_NET_OFFLINE=true mise run scaffold:check`. Both checks run
Cargo directly, without trusting the generated `mise.toml`, and remove the
temporary workspace afterward.
