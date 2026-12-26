# Build a core around recorded play

A **play profile** records which code a core runs while its frozen suites
replay. The compiler then keeps hot code together and moves rare cases out
of the way. This is profile-guided optimization (PGO). It doesn't change
what the core computes, but verify the optimized build all the same.

It helps most on handheld CPUs with small instruction caches:

| Core | Measured on | Change in frame time |
| --- | --- | --- |
| PSX | Cortex-A53, Linux, six games | 11–14% less |
| SNES | Apple M4 Max, three games | 5–6% less |

PSX was recorded on a Mac and timed on the ARM Linux board. Three of its
games were also timed with a profile that didn't include them, and gained
13–14%. Measure each core before quoting a number for it.

## Record a profile

You need trusted local suites and `rustup component add llvm-tools`. From a
core's checkout:

```sh
mise run pgo:record             # replay every acceptance case
mise run verify                 # build with the new profile, then compare
git add libretro/pgo.txt.gz
```

`pgo:record` replaces `libretro/pgo.txt.gz`: function names, branch counts
and common call targets, usually under 100 KB. It holds no game data, inputs
or paths. To choose other cases, add `suite run` options, as in
`mise run pgo:record -- --suite ntsc`. Cover
ordinary play, including menus and video, because code that never ran is
treated as rare.

## Use it

`mise run build:export` and [release packaging](releases.md#publishing-binaries)
apply the profile automatically. A core without one builds normally. Plain
`cargo build` never uses it.

One profile is used for every target. Function names contain an ID for each
crate, and it changes with the target, so the tool stores names without IDs.
Before each build it does a quick unoptimized one to read the IDs, then puts
them in. Builds take about twice as long.

**Some targets use less of it.** The compiler skips functions whose branches
differ from the recorded build. For a PSX profile recorded on an ARM64 Mac:

| Target | Recorded work used |
| --- | --- |
| Android ARM64 | 95% |
| Linux and Windows x86-64 | about 85% |
| Linux ARMv7 | 57% |

On ARMv7 the skipped functions include pixel drawing and sound mixing.
Leaving the same functions out of a Cortex-A53 ARM64 build cut the average
gain from 12.6% to 6.4%. ARMv7 itself hasn't been timed.

**Such a target can have its own profile**, which replaces the shared one:

```sh
sh tools/pgo.sh instrument --target armv7-unknown-linux-gnueabihf
# Replay the suites with that core on the target, or in an emulator, with
# LLVM_PROFILE_FILE=/some/folder/%4m.profraw set.
sh tools/pgo.sh import --target armv7-unknown-linux-gnueabihf /some/folder/*.profraw
```

This writes `libretro/pgo-armv7-unknown-linux-gnueabihf.txt.gz`, which only
that target uses. Build with the same linker and CPU settings as a release;
the source archive's `REBUILD.txt` lists them. Emulation is fine for recording,
because a profile counts branches rather than time. Record both again when
hot code changes: packaging also stops if a target's own profile is stale.

The core's `Cargo.toml` must set `lto = "fat"` and `codegen-units = 1` in
`[profile.release]`. Otherwise names depend on how the compiler splits a crate.
Set extra compiler flags in the environment, not in a Cargo config file: a
profiled build can't add to those, so it stops instead of dropping them.

## Keep it current

The compiler ignores the profile for any function whose branches changed.
Builds still work, but get slower without a warning.

```sh
mise run pgo:check
```

This fails when less than 90% of the recorded work matches the source on
ARM64, or 75% on x86-64. Run it before tagging: **release packaging stops on a stale profile**,
and its log shows the share that each target uses. Record
again after large changes to hot code such as an interpreter. When comparing
such changes, record a profile for each side or build both without one.

## Add it to an existing core

New cores from [`lab new`](scaffold.md) have this already. For others, after
pinning an SDK revision that contains `tools/pgo.py`:

1. Copy [`tools/pgo.sh`](../templates/emulator/tools/pgo.sh) and the
   `build:export`, `pgo:record` and `pgo:check` tasks from the
   [starter](../templates/emulator/mise.toml). Add `llvm-tools` to its Rust
   components.
2. Set the release profile above.
3. Update the packaging recipe in the release workflow to the same revision.
4. Record, verify, and time the result on a handheld.
