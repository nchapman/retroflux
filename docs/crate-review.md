# Crate review

Prefer fewer, useful packages. A public API needs an actual caller or a
verified integration, not just an example written to demonstrate that API.
A separate package also needs a reason to build, depend on, test or ship it
independently. A single caller can justify an important boundary (a proc
macro, a device backend or the independent ABI oracle, for example).

This is a working list, not a commitment to add features. Start with the
first open follow-up below. Names omit `retroflux-` except for the desktop app. The
[architecture](architecture.md#workspace-boundaries) describes the current
boundaries; this page records what to challenge and why.

## How to work a row

1. **Find the real users.** Start with `cargo metadata --locked --no-deps
   --format-version=1` in the SDK and each port. Check `cargo tree --locked
   --workspace -e normal,build` separately. Inspect source, feature gates,
   examples, generated code, dynamic loading, scaffolds, release tools and
   docs. A workspace declaration isn't a consumer. Absence from the frontend
   doesn't mean absence from a core.
2. **Split investigation, not ownership.** Give read-only agents the same
   question across GB/GBA/NES/SNES, Genesis/PSX/Dreamcast, Neo Geo/PICO-8
   and Pulse. Have another check hosts, Lab and shipping paths. Use the
   migrated checkouts, not unrelated default branches. Record a call site,
   workaround, upstream constraint and test for each real use. Reconcile
   conflicting evidence before editing. Assign one writer per shared API;
   port writers can then work in parallel in disjoint checkouts.
3. **Decide.** Remove unused behavior. Fold a useful operation into its
   natural owner if that doesn't add unrelated dependencies. Rewrite around
   an existing caller when that eliminates duplicated or error-prone work.
   Otherwise keep the boundary and say why. Don't move unused abstractions
   into a bigger crate to improve the count. Don't merge guest timing,
   licensing, hardware policy or state formats just because code looks alike.
4. **Prove the change.** Follow the [capability trace](design.md#trace-a-capability-across-the-platform).
   Check both author and embedder APIs, native, import, export and Lab paths;
   label unsupported or irrelevant paths. Read pinned emulator source for
   guest behavior and [RetroArch](clean-room.md) for frontend choices. Test
   the old failure or invariant first, then check the real consumers. Run
   `mise run check`, affected port checks and the applicable gates below.
   Keep replay identities, state bytes, AV and timing evidence distinct.
   Never use a synthetic demo as proof of gameplay or make a private run
   without authorization.
5. **Review each project.** Run the standard `review` tool separately in
   every project with code changes. Include adapter, example, test and build
   changes. Use the pass's starting revision in each repository so earlier
   commits aren't missed. Follow [release pinning](releases.md): verify and
   publish the SDK before pinning consumers. Never commit local overrides,
   unpublished pins, private paths, assets or captures.
6. **Review the whole crate pass.** Before closing each row, give a fresh
   read-only agent the starting revisions, final diffs, intended behavior and
   verification results across projects. Have it trace the contract from
   producer to consumers, including unchanged callers, feature gates, pins
   and unsupported paths. Ask what the individual reviews and tests missed.
   This is in addition to the per-project reviews, not a substitute.
7. **Close the row.** Triage both sets of findings, explain dismissals and
   rerun affected checks after fixes. Record the decision, evidence, affected
   consumers and any limits or unfinished work before moving on.

## Baseline and decisions

The starting inventory at `e75d6b7` was **42 workspace packages**, including
applications, tools and fixtures. Nine port worktrees used that SDK revision.
This is a source and dependency review, not a claim about all external users.

| Package | Decision and evidence |
| --- | --- |
| `signal` | Remove. No caller outside its own tests and example. Its held-level averages cannot replace GB's band-limited resampler or GBA's impulse and filter history. Keep those in the machines; don't re-export the integrator from DSP. |
| `time` | Fold the wall-clock contract into `sdk`. The ports use the SDK types, not this package. Only the Lamp example used the generic divider; its fixed ratio is 150/60. Remove the unused general clocks, entropy and input replay APIs. Preserve SDK clock injection, reset and restore semantics. |
| `seek` | Fold [verified native seeks](seeking.md) into `test-host`, which already owns the necessary dependencies. No direct port users, but a [GB investigation](investigate.md) used checkpoints to skip 1,200 steps. Use the same optional fixed clock at indexing, fresh load and after restore. Don't add an SDK dependency to `trace` or use checkpoints for cold benchmarks. |
| `profile` | Fold [analysis and rendering](../apps/retroflux-lab/src/profile/analysis.rs) into Lab, the only application using them. Remove unused library wrappers; keep the profile CLI, capture budgets, JSON schemas and report assets. Core workers use `test-host::profile`, not the analyzer. |
| `recording` | Keep the independent, verified file format. Lab, desktop, native tools, trace and export share it without depending on a test harness. `Replay::open` validates the file; the consumer still checks the expected content, controller layout and whether playback must start at step zero. |
| `trace` | Keep optional core instrumentation and Lab readers together, independent of the SDK. GB uses SM83 observations. Four ports share register reports and seven have physical watches, including two fixture-only implementations. Keep checkpoint execution in `test-host`. |
| `archive` | Keep decoding independent of the ABI loader. Remove the unused ZIP-only readers, not the exact-member resolver. The latter takes a verified name and size budget; GB also checks unselected ZIP names, so retain that stricter port policy. |
| `test-host` | Keep the dev-only harness used by all nine. Remove the unconsumed timing shortcut tester and the two path-only route callbacks that discarded the expected member name and size budget. Keep v1 and positional sampling: existing workers still call them. |
| `dsp` | Keep fixed-point math and bounded stereo staging independent of playback. All nine ports use it. Share prefix retention, not guest speculation, clock or overflow policy. |
| `compare` | Keep normalization shared between native tools and Lab. Capture rumble only when selected, alongside AV timing; compare the first differing port and motor at a step boundary. No device mapping or output. [Lab](diff.md) still checks libretro negotiation; [native comparison](native-comparison.md) observes writes directly. |
| `state` | Keep the optional, dependency-free codec used by eight ports. Share explicit zero filling, not device layouts or padding validation. |
| `worker` | Keep ordered, owned batches shared by disc read-ahead, Dreamcast TA, PSX GPU and both Neo Geo output lanes. Keep speculation and failure recovery with the machine. |
| `disc` | Keep CHD storage, verified relative access and image parsing independent of drive timing. PSX now uses the mounted CUE reader. Remove the unused path, eager set, sibling mount and fixed-budget identity wrappers. |
| `cpu` | Keep the `no_std` arithmetic and decoder toolkit. All nine ports use it; the recompiler implements the same `Word` trait for symbolic values. Test one copy through both paths. |
| `cpu-macros` | Keep the host proc-macro target. Eight ports use it through the CPU re-export. Use the existing grouped decoder in Genesis instead of a second dispatch map. |
| `recompiler` | Keep executable code generation and invalidation independent of the CPU toolkit. Share range invalidation, not instruction fallback policy. |
| `graphics` | Keep optional device bindings independent of the SDK and loader. Share device classification, not guest rendering or host selection. |

### Compatibility and verification

The first batch takes the workspace from **42 to 38 packages**. These are
source changes for out-of-tree Rust users. Use the SDK's existing wall-clock
exports, `retroflux_test_host::seek` for diagnostic indexing and Lab's
[profile commands](profiling.md) for analysis. Use `open_member` or
`load_member` with the [bounded resolver](native-workloads.md#open-one-route-at-a-time)
for cartridge workloads. Older port revisions can still use the APIs at
their original pins. Keep exhaustive native channel matches up to date with
`Channel::Rumble`. No recording, guest snapshot or libretro ABI change.

In addition to the workspace tests run `cargo test --locked -p retroflux-test-host
--example lamp` for fractional phase, snapshot rejection and overflow. Check
Lab's report selection script and profile CLI as well as Rust unit tests.
Use disposable port copies with the candidate SDK and confirm Cargo resolves
**every** Retroflux dependency locally before running the public checks.

### Recording pass

Lab now checks frozen recording identity, length, content and controller
pins through the same reader for evaluation, transition probes and
minimization. A core's actual content is still checked after loading:
the selected archive member, not the container, determines its identity.
Boot probes require default controllers. GB's direct register replay now
rejects both single-pad and explicit pins, like its workload reader.

### Trace pass

Keep `trace` independent of the SDK. All nine ports opt in; none includes it
in the default normal/build graph. The core implements `ObservedEmulator`
and a native caller supplies a watch to `NativeSession::step_observed`.
This isn't a libretro import or export callback. Lab reads SM83 captures and
timelines; the [actors example](../crates/retroflux-test-host/examples/actors.rs)
exercises the timeline producer, not a port or an ABI adapter.

| Port | Evidence and boundary |
| --- | --- |
| GB | SM83 instruction and bus streams, register rows and physical WRAM watches. A bank switch doesn't move a previously observed store. |
| NES | CPU RAM mirrors share a watch. Register capture disables folded polling and bulk OAM DMA to preserve individual accesses. |
| GBA, SNES | Register rows, not watches. GBA selects aligned byte lanes within its explicit I/O window; SNES folds banks and records DMA ports. |
| Genesis, PSX, PICO-8 | System RAM watches on Genesis and PSX; a 16-bit RAM offset on PICO-8. Genesis also supports its display fixture. |
| Dreamcast, Neo Geo | Display-byte watches on synthetic fixtures only, not game RAM coverage. |

GBA, NES and SNES now share [scoped collection](execution-coverage.md#collect-register-evidence-in-a-diagnostic-build),
not one global collector. GB and Lab pass rows directly. Removed the unused
`execution::{Decoder, Decoded, Flow}` extension and the instruction-only
`sm83::{Header, Reader}` wrappers. Use `TraceHeader` and `TraceReader` for
validated records instead of reading individual raw records. No file layout
changed. A partial SM83 output error now prevents subsequent publication
through `finish`; a rejected record that wrote nothing can still be corrected.

**Keep watches cold.** Run the GB and NES [watch tests](timelines.md#physical-byte-watch)
with the two-step synthetic fixtures. Queries for steps 2, 1, 2 matched
cold reports only when observing the full prefix. That's five observed
steps plus two to build the index versus five cold. Starting at step 2
instead lost both GB stores and restarted the NES store count even with
the right final NES byte. A checkpoint doesn't contain observer history.

### Test-host pass

Keep the dev-only crate. [Native profiling](profiling.md#native-harness-protocol)
shares counting sinks, untimed replay, timing and dense counter collection.
A core implements `Emulator`; the worker supplies a fresh machine, the
validated workload, a concrete sample symbol and the counter step. Lab
joins the rows against the full replay digest. Neither libretro direction
runs this protocol. This changes no core callbacks or recording formats.

- GB observes only measured steps; GBA scopes capture around each step.
  NES and PICO-8 discard pre-roll counts; PICO-8 also checks distributions.
- Genesis and SNES prepare the first machine before READY. Keep their
  smaller matrix limits and SNES's summary and opcode selection.
- MVS keeps intact archives, firmware, verification clock and sound-thread
  sampling separate. PSX needs GPU wait, readback and renderer refusal
  checks. Dreamcast's replay tool doesn't implement Lab capture.

The test-host probes cover shutdown in all three paths, selected inputs and
dense series. The MVS no-content fixture checks a two-step window against
the same steps in a full pass. Lab's filter recognized one optimized sample
root in each of the eight workers and the separate MVS sound build. macOS
`sample` also captured rooted stacks on PICO-8's synthetic draw fixture
(first 21, 1,500 frames, 60 repeats). On frames 21–80, the old and new
release workers agreed on the full digest and all 81 counter series. Lab's
paired comparison also ran against the pin-only base (`605c339` to
`7eef81c`). These checks don't cover gameplay, firmware or Linux sampling.

### Archive pass

Keep `archive` independent and keep the loader's re-export. **Check the
native package, not just the workspace.** With SDK `6903dc6` on macOS
ARM64, count distinct name/version pairs in `cargo tree --locked -p PACKAGE
-e normal,build,dev`. Compare `--workspace` separately and check each
export with `-e normal,build`.

| Native tools | Resolver and evidence |
| --- | --- |
| GB | Direct archive dev-dependency: 98 → 91 packages. Keep the extra ZIP name checks. The workspace stays at 101 because parity tests in the separate export package still load cores. |
| Genesis | Direct archive dev-dependency: 120 → 113. Workspace 123 → 117: parity uses the export ABI, not the loader. |
| GBA, NES, SNES | Keep the re-export. Each native package already uses the loader for parity. Adding a direct dependency in disposable manifests removed no packages. NES also has a separate export host. |

No export gained or lost a normal/build dependency. The five GB and six
Genesis synthetic benchmark digests matched before and after the switch.
Check archive behavior separately with the GB ZIP and Zstandard probes,
Genesis named-member test, decoder, loader, workload and Lab suite tests.
This isn't a speed comparison or a gameplay replay.

For [paired builds](bench-compare.md), the first compatible bases for the
new imports are GB `6849b23` and Genesis `058387b`. Older manifests don't
expose the decoder directly to the overlaid examples.

The SDK doesn't unpack files. Export reports `Emulator::BLOCK_EXTRACT`;
the loader honors it or selects a member for [playback](architecture.md#content).
Lab freezes the selection. [Native tools](native-workloads.md#open-one-route-at-a-time)
resolve that exact name, not the first matching extension. Intact MVS ZIPs
and path-backed CHDs bypass this resolver. The other ports and Pulse don't
need a new decoder dependency.

### Comparison pass

Keep `compare` separate from Lab's process and loader policy. GB, GBA,
NES, SNES, Dreamcast, PICO-8 and Pulse use the parity harness. Lab and
test-host share capture and difference reporting. No current port links
the native two-core replay driver into a shipping build; the
[archived GB investigation](investigate.md#historical-cross-check) used it
to isolate a real regression without the ABI.

Don't add a fixed-time argument. The two ports that read the SDK wall
clock already accept [deterministic options](native-comparison.md#choose-the-clock-before-comparing).
With SDK `6903dc6`, disposable native comparisons used neutral inputs and
public probes:

- GB `6849b23`: the MBC3 rollover cartridge matched itself for 75 steps on
  video, audio, AV, system RAM and RTC with both sides set to Emulated.
  Leaving only the candidate on Real time produced an RTC difference at
  step 1. Use the existing fixed-clock headless tests for offline catch-up.
- Neo Geo `37254d0`: the no-content self-test matched for 65 steps on video,
  audio, AV and system RAM in verification mode. This doesn't compare calendar
  bytes or establish parity with FBNeo. Neither probe is gameplay.

GBA and SNES use guest time. Their native/export checks now exercise
`Parity::rtc` and `restore_rtc`: the GBA divider belongs to the host image,
but the SNES S-RTC prescaler rewinds with the machine. No other port or
Pulse reads the SDK wall clock. Don't infer a host clock dependency from
a device name or a nonempty RTC region.

### DSP pass

Keep the dependency-free arithmetic and bounded PCM queue in `dsp`. All
nine ports use it; Pulse and the host audio device don't. Dreamcast was
the only port copying and reinserting a queue prefix. [Truncate in place](dsp.md#discarding-speculative-output)
at rewind and on a snapshot copy. GB still saves the pending FIFO in order;
SNES and PSX still drain whole batches. The port selects which end to drop
on overflow.

This happens before `AudioSink::write_samples`. The native sink, libretro
batch and single-sample callbacks, loader and Lab only see submitted audio.
Truncation can't retract submitted pairs. No state format, controller input,
resampler or clock change.

Against `4eb4b8c`, 12 paired runs of the [DSP gate](dsp.md#dsp-performance-gate)
matched all 15 digests with zero measured allocator activity and no slowdown flags.
Those workloads don't use `truncate`. The separate allocation test covers
a wrapped prefix and measures truncation and refill after a partial drain.

A disposable Dreamcast release probe compared `9453018`, its pin-only
update to SDK `d2020c6` and the same update with in-place rewind. Start
with an empty or wrapped queue, mark, then time one synthetic `[55, -55]`
input tick and a rewind to the mark (100 warmups, 32,000 iterations,
12 alternating pairs). The worker normally speculates with silent input.
Full sound snapshots matched in all three builds. Against the pin-only
control, median time fell from 229 to 188 ns for 32 retained pairs,
707 to 189 ns for 735, and 1,572 to 189 ns for 2,048. No clear change
at zero. These are synthetic rollback costs, not frame or gameplay times.

Dreamcast's wrapped-mark test compared unheard PCM and complete state bytes
after a partial host drain, both in place and on a snapshot copy. The
original test disc matched native versus export across reset and restore.
Before and after the change, Flycast `6c97987` matched 5,376 voice observations
and two 384-tick ARM7 traces (interpreter and ARM64 block driver). Those
probes check the devices, not speculative scheduling. No private discs,
firmware or gameplay replays were used.

### State pass

Keep the [codec](state-codecs.md) independent of both the SDK and DSP.
Eight ports use it. The starter and Lamp use owned records; Pulse defines
its own bytes. PICO-8's unused workspace declaration wasn't an actual
dependency. Removing it doesn't change its JSON or compressed snapshots.
The original consolidation (`7a420b0`) already removed `checked_size`;
cursor overflow and section bounds still apply.

Share **writing zero bytes**, not a queue format. `Writer::zeros` checks
the entire span before clearing it. This replaces zero arrays in GB, Genesis
and PSX, including PSX's chunked GPU padding loop. A reader must still
know which unused bytes matter. The counts below are little-endian;
each live slot holds one left/right pair.

| Device | Count and storage | Unused slots on read |
| --- | --- | --- |
| GB APU | `u16`, 2,323 signed 16-bit pairs | Skip |
| Genesis YM2612 | `u16`, 889 signed 32-bit pairs | Skip; live samples must also fit the chip clock and signal range |
| PSX SPU | `u16`, 4,096 signed 16-bit pairs | Require zeros |
| Dreamcast AICA | `u32`, only the live signed 16-bit pairs, at most 4,096 | None in this field |

The SDK checks the state size for each context. The libretro export
clears its advertised buffer and selects the payload. Native writers
can't assume the caller did that. The loader and Lab's checkpoint and
restore probes treat the device bytes as opaque.

Disposable probes compared GB `8c49f86`, Genesis `6a56614`, PSX `b376120`
and Dreamcast `da1d11e` against SDK `3612d95` and the port changes. All 20
images matched byte for byte: empty, single-pair, partially filled and full
queues plus PSX CD, GPU and two MDEC checkpoints. For each audio device,
short, trailing and oversized-count images were rejected on both sides.
Changing the last unused byte produced the results in the table.

GB, Dreamcast and PICO-8 also passed native/export cross-restore with
synthetic content. PSX's BIOS and disc check requires private inputs and
wasn't run. None of this establishes upstream file compatibility or
gameplay parity.

### Worker pass

Keep [worker](../crates/retroflux-worker/src/lib.rs) independent of the
SDK, the frontend playback thread and the disc reader. It handles ordered
delivery, inline fallback and joined shutdown. The caller decides how much
work to lend and whether losing it is recoverable. No new API or pin is
needed at SDK `3612d95`.

- Neo Geo replaced two sets of channels and thread joins. The MVS sound
  and display lanes each lend at most one job. Both still request a thread
  even on one CPU. If spawning fails, finish live rather than speculate
  inline. Sound keeps its checkpoint until the first intervening bus access
  or the end of the interval. Video checks the live display inputs before
  adopting pixels and sprite latches. These are port optimizations, not
  [FBNeo's scheduling](https://github.com/libretro/FBNeo/blob/88e7f4a5966d1f5f6e9a6ea889c406dce7b3d4ab/src/burn/drv/neogeo/neo_run.cpp).
- Dreamcast keeps the original TA bursts. A stopped list worker can lose
  partial geometry; the caller can parse the bursts again. A gated test
  restores one TA with an abandoned job and another owner's pass queued.
  It checks the surviving pass, restored interrupt result and continuation
  bytes. The sound worker's recall protocol and the renderer's device
  ownership don't fit a simple ordered queue.
- PSX lends the only GPU canvas. A failed draw is fatal when VRAM is due;
  the machine takes the canvas back before returning from a frame, including
  error returns. There's no public mid-frame restore. Tests compare inline,
  early and delayed drawing and close a busy worker.
- [Disc read-ahead](../crates/retroflux-disc/src/cache.rs) cancels queued
  speculation before draining or joining. Dreamcast records wait time with
  `timeline` and counts demand fills with `profile`. PSX disables prefetch
  under `profile`. Genesis uses the decoder synchronously. The other five
  ports and Pulse don't need a worker.

These queues are internal to the cores. Native and exported sessions run
the same code; the libretro loader and Lab see frame output and state, not
jobs. A disposable shutdown probe unwound the caller 200 times. Queued
jobs finished in order or stopped at the injected worker failure. The
caller saw its own panic and no live result sender after dropping the queue.

Neo Geo `344111f` and the migration matched all 122 profiling counters on
each of 120 no-content steps. A separate release probe used the verification
clock, 60 warm-up steps and 600 timed steps. All 12 alternating pairs
matched the verification digest. The median paired time rose 1.6% on
this synthetic workload; the standard bar benchmark doesn't exercise MVS.

All 23 generated MVS programs matched the checked-in FBNeo results
both uninterrupted and across restore. Native/export probes passed for
Neo Geo (88 no-content steps including restore and reset) and Dreamcast
(synthetic CHDs). This didn't run private suites, a live FBNeo comparison
or the PSX BIOS/disc probe. It doesn't establish gameplay parity.

### Disc pass

Keep [disc](../crates/retroflux-disc/README.md) separate. Only Genesis, PSX
and Dreamcast need the CHD decoder and its dependencies. Both native and
exported full-path loads give the core an [open file](../CORE_SDK.md#mount-a-disc-image).
Use `Chd::from_reader`, not the removed `Chd::open`. The libretro loader hands
off a path; neither it nor Lab interprets the guest's track layout. The
[frontend's save ownership check](architecture.md#save-ram) isn't a disc mount.

- Drop `Playlist::open` and `Cue::open`. Keep bounded parsing and
  [descriptor-relative opens](../crates/retroflux-disc/README.md#sets-and-cue).
  Genesis can start with a missing later disc. PSX validates sector zero of
  **every** entry before accepting the set. Opening all paths first would
  change which error it reports. Genesis also has its own WAVE and compressed
  audio handling, unlike PSX's sibling BINs.
- PSX keeps the mounted CUE instead of copying a file index and calculating
  offsets again. It asks for sectors relative to INDEX 01, including negative
  offsets for stored INDEX 00. Physical CHD padding isn't part of the guest
  track description. The drive still chooses when to read, synthesize a
  virtual gap or deliver an interrupt.
- Don't normalize CHD postgaps. Genesis counts them on the drive clock
  (Genesis Plus GX `51348f6`, `core/cd_hw/cdd.c`), Dreamcast ignores them
  (Flycast `6c97987`, `core/imgread/chd.cpp`), and PSX rejects them.
  See Beetle PSX `0e58788`, `mednafen/cdrom/CDAccess_{CHD,Image}.c` for
  the distinction between image offsets and disc time.
- Replace `identity` with `fingerprint` and an explicit length and budget.
  PSX samples up to 64 windows from the first BIN and two from each later
  one, and includes the original sheet. Dreamcast still hashes the CHD
  header. Neither key proves the contents of a set. The SDK's recording
  identity covers the entire selected file, not referenced files.

A synthetic PSX playlist compared all nine sectors of a padded CHD and a
split CUE in seek order, including the recorded audio pregap. Truncating
the audio file after mount failed the affected read without spoiling the
preceding sector. The SDK tests exercise malformed maps, playlists, links
and failed speculative reads. In 200 disposable runs with 32 hunks of
lookahead, interrupting prefetch, continuing, seeking and dropping the
reader preserved every requested frame and released every source. The
amount of work cancelled varied with scheduling.

Before pinning `e91c68f`, 99 targeted release tests passed across the three ports.
The PSX suite also checks malformed sets, old state keys and sector deadlines.
Genesis tests cover deferred open failures and tray restore; Dreamcast tests
cover field boundaries, clones and timed DMA. Dreamcast's native and exported
cores also matched on synthetic CHDs across reset and fresh-session restore.

PSX `541d845` and `6568655` each read 8,192 synthetic CHD sectors five times
per release run, checking the sector markers. Across 12 alternating pairs,
the median paired change in elapsed time was −0.6% (compare each run's
median). That's a sequential CHD check, not a CUE benchmark or evidence
of a speedup. No private BIOS, disc or gameplay comparison was run.

### CPU pass

The [toolkit](../crates/retroflux-cpu/src/lib.rs) serves machine authors.
Native and exported sessions execute the same guest implementation. The
embedder and libretro loader don't dispatch instructions. Lab observes the
outputs, not decoder coverage. Pulse has no CPU to emulate.

- GB uses half carry, GBA and SNES consume structured flags, and PSX uses
  signed overflow without constructing a guest status word. NES uses
  `add_in_page` for low-byte wrapping but owns the dummy read. Keep those
  distinctions. GB, NES, SNES, Genesis and Neo Geo use `byte_cases` in
  instruction tests.
- Genesis and Neo Geo both decode 68000 and Z80 instructions, but their
  buses, timing and shortcuts differ. Dreamcast uses SH-4 identification
  for timing as well as decoding for execution. Don't move those policies
  into the toolkit.
- PICO-8 only needs word operations for its RNG. Its concrete versus
  recorded RNG test passed; the drawing benchmark isn't a CPU probe.
  The optional `record` feature is for tests, not the production symbolic
  execution shared by PSX and Dreamcast.

The [CPU gate](cpu-performance.md) now builds eight pinned ports against
one local CPU and macro pair per side. Changing the direct dependency alone
left the Git recompiler using a second CPU. A local Git regression test
checks that both callers see each toolkit's distinct result while the
recompiler itself stays pinned. That [matrix](../tools/cpu_gate/matrix.toml)
used the ports at SDK `e91c68f`; no runtime API or guest SDK pin changed
during the CPU pass.

A cross-project review caught a failure outside the synthetic timings:
Genesis `6ae9574` rejected the startup settings exported by its own Lab.
At `a653d78` the shared benchmark and profiler reader applies US region,
SMS FM and Genesis audio filter settings. Generated cartridges replayed
with the options from the project file matched direct native loads and
differed from defaults in all three modes. The gate selects these suites
before native export so Sega CD firmware doesn't enter a v1 workload.

Dreamcast `d6c3cd7` checks SH-4 stores and ARM7 sums on a second machine
with split execution budgets. Neo Geo `eca2590` checks 68000 progress,
Z80 replies and watchdog state on every board interval. Both use generated
programs. In eight paired native runs against `c3a3e41` and `f72e106`,
respectively, all digests matched. Median changes were −0.58% (SH-4),
+1.00% (ARM7) and −1.73% (MVS). Both sides used the same new harness
and unchanged emulation code; these are controls, not speedups.

The macOS ARM64 matrix against `a8fe0fe` (Rust 1.99.0, eight initial
pairs) matched digests on all five toolkit and 26 guest cases. After the
Genesis fix, all six of its cases also matched in eight native pairs and
12 CPU gate pairs at the new pin. Text sizes matched within each CPU gate
pair of builds. No regression was confirmed. Separate
24-pair runs cleared the irregular-byte and SNES BG1 watches and the noisy
NES indexed case (−0.15%, +0.17% and +0.24% respectively). These probes
don't establish generated-code performance or gameplay parity. No private
`cpu:verify` run was authorized.

### CPU macro pass

Keep [the host proc macro](../crates/retroflux-cpu-macros/src/lib.rs)
separate from the `no_std` CPU library that re-exports it. Eight ports use
`#[decoder]` in the machine shared by native and exported sessions. PICO-8
builds the dependency but doesn't use the attribute. Pulse, the embedder,
the libretro importer and Lab don't decode guest instructions.

**Keep selection separate from legality and timing.** A named row can
trap. Only the explicit fallback identifies as `None`. The macro now rejects
suffixes it used to ignore on widths, group sizes, encoding strings and
profile names. No new syntax or dispatch strategy was needed.

- GB checks the exact 11 holes in its base map; the CB map and NES's
  specialized map are complete. SNES derives 65C816 execution and length
  from the same rows. Count SPC700 work when it runs, not when its const
  decoder builds the program table.
- GBA profiles ARM and Thumb selections separately from failed predicates
  and early branches. Neo Geo's new tests compare [generated buckets](profiling.md#profile-a-cpu-decoder)
  with actual steps. A reserved MOVEQ counts as a dispatch without a family;
  a Z80 prefix can select two rows in one dispatch. The SDK also checks all
  65,536 words of an interleaved grouped map against independent selection,
  identification and profile expectations.
- PSX shares maps with its recorder; Dreamcast has separate SH-4 maps.
  Counting every selection would conflate recording and execution. Check
  [refusal and fallback](#recompiler-and-graphics-psx-and-dreamcast) separately.

Genesis now uses `group = 4` instead of reconstructing each 68000 word
in a second 16-way match. Keep its non-inlined boundary and GX timing
gate. The exhaustive main-CPU test now checks that illegal words stack
the opcode PC and vector in 34 cycles without reading beyond the prefetched word
(Genesis Plus GX `51348f6`, `m68ki_exception_illegal`). A disposable
comparison against `a653d78` matched serialized CPU state, bus events and
RAM for every word in three status configurations on both the main and
Mega CD CPUs. That's equivalence on those inputs, not reference parity.

Before repinning, the [CPU gate](cpu-performance.md) against `6185c75`
matched all 31 probe digests and text sizes (eight pairs, macOS ARM64,
Rust 1.99.0). With 24 pairs, NES indexed cleared (−0.07%); irregular byte,
sparse 32-bit and PSX remained below the regression threshold but on watch
(+1.48%, +1.99%, +1.40%). Each change was smaller than its paired MAD.
Rebuilding the toolkit, NES and PSX pairs with the same gate helpers and
comparing the full Mach-O `__text` sections showed byte-identical code
within each pair. These are not evidence of a dispatch slowdown.

The starter and all nine ports moved to SDK and Lab `d612c4b`. All nine
port checks passed. In 12 native pairs against their previous revisions,
Genesis `698800b` and Neo Geo `4126ce8` matched all eight probe digests.
Median changes: −0.47% on Genesis, +0.59% on its 68000 EA probe, −0.19%
on MVS. The updated matrix passed the pin check in the migrated worktrees.
After repinning, 12 pairs matched all 31 digests and text sizes. PSX was
the only watch (+1.01%, MAD 3.62 points); no regression was confirmed.
No private replay or `cpu:verify` run was authorized.

Separate source-review leads: probe GBA Thumb `E800–E83F`, extension and
reverse slots, ARM swap aliases (mGBA `26b7884`) and NES immediate NOP
operand reads such as `89` (FCEUmm `fb919fb`) against their pinned binaries.
These differences predate this pass. Don't change guest policy based on
row coverage alone.

### Recompiler and graphics: PSX and Dreamcast

The same two ports depend on both packages in production. The reasons
are independent: a machine can generate code without a device, and an
interpreter can draw on one. Neither should pull executable memory or
driver bindings into every core. The native and exported machines share
these paths. Embedders choose core options and lend devices; the libretro
loader and Lab observe negotiation and output, not JIT entry.

**Recording and fallback.** PSX uses `Builder` directly with the same
instruction implementation as the interpreter. A block exit commits
a pending load. If the recorder can't inspect a known jump target, it
now backs up rather than committing a slot load early. With the cache
off, the target in cached RAM must see the old register. At a misaligned
target the first exception-handler instruction must see it too (Beetle
`0e58788`, `mednafen/psx/cpu_run.h`: fetch fault before load retirement).
Test both against the interpreter, recorded blocks and eager code.

Dreamcast uses `Guest` for SH-4, not ARM7. Its separate recorder deliberately
leaves traps, sleep, exception return, TLB load and the BIOS call to the
interpreter. An SR or FPSCR pop can change modes and retry the instruction.
Guard it **before** a device read: Flycast `6c97987` reads once in
`core/hw/sh4/interpr/sh4_opcodes.cpp`. A second sound DMA status poll
can return a different value. Both port regressions check actual JIT
entries, not just block creation. Unsupported hosts, denied executable
memory, Dreamcast profiling and PSX geometry correction can preclude
generated execution.

Dreamcast now splits device writes at the RAM mirror for both the
follower and `CodeMap::wrote_range`. Check code on both sides and just
outside the transfer. Keep the separate decoded-code epoch, and don't
turn PSX's individual bus writes into DMA ranges.

**Device ownership.** PSX's optional enhanced renderer uses GLES 3.0 or
Vulkan graphics. Dreamcast requests GLES 3.1 or Vulkan graphics and
compute. Pixel output there still needs an owned GPU. Its Vulkan selection
now uses the same software evidence as a lent device: a GPU type doesn't
override a software renderer name. Keep ranking and opt-in in the port.
[Intermediate submissions](sdk-video.md) and the final presentation have
different owners; a host still needs the output image after recording.

**Rust API changes.** Clear the compiler and its map together with
`Compiler::clear`. The map-only reset and the scalar `FloatMode` arithmetic
oracles are internal; record with `Builder::float` and `dot`. Remove unused
`Source::Rom`: report `Unknown` for untracked instructions or use the
lower-level recorder as PSX does for BIOS code. Use `VkFrame::view` to draw,
not the removed `image()` accessor. No ABI or snapshot format change.

**Verification.** On macOS ARM64 the [recompiler gate](recompiler.md#checking-a-change)
against `ad07b40` matched all 40 states (aggregate instruction change
+0.0%, individual changes within 0.7%). Strict preflight entered generated
code for both deadline modes. The Pulse GL and MoltenVK gates passed.
PSX's enhanced renderer tests used Vulkan; Dreamcast's lent-device tests
compare against owned-device pixels, audio, memory and state. Replacing
the device **and restoring a snapshot** does not test unexpected loss
with a pending surface. The Dreamcast synthetic SDK/export probes also
matched across reset and restore.

At this stage the ports built on published pin `d612c4b`, which has both shared
operations. Disposable builds with the candidate SDK passed the port
recorder and Vulkan tests and all-feature workspace checks. Dreamcast's
12 native benchmark pairs matched all three digests. The standard PSX
boot comparison needs private media and selects the interpreter.

For a generated-code comparison, use PSX's `cached_loop` and Dreamcast's
`around` with the RAM increment loop (`63b2 7301 2b32 e300`). Enable the
recompiler, warm up for ten frames or fields and time 900 more. Compare
the final serialized state digest and JIT entry count to PSX `e68b971`
and Dreamcast `c13e838` on their original SDK. Both matched (14,191 and
7,281 entries respectively). Over 24 paired runs, median changes (−0.55%
and −0.45%) were smaller than the variation between runs of two copies
of each baseline. These synthetic loops test steady execution,
not the exceptional cases above or gameplay. No private acceptance or
other host targets tested.

**Separate Dreamcast leads.** Investigate paired FMOV across mapping
boundaries and a store-queue flush overwriting the running block. On
Linux GLES, require successful fence completion before reading a persistent
mapping; test revocation before any CPU read or save. The current wait
ignores timeout/error and abandoned rows can turn black. Test borrowed
GL state including rasterizer discard, and automatic fallback when Vulkan
opens but painter creation fails. These port-specific paths need separate
device and guest coverage, not changes to the shared graphics contract.

### Contracts and generated exports

All nine emulator workspaces depend on all four packages in their
normal/build graphs when including exports and optional targets. Keep
them separate. A native machine implements `Emulator`; it need not
define C symbols. A host can step a `Session` without implementing a
machine. Both libretro directions use the generated 25-entry table,
not each other. The [raw diagnostic core](../tests/test-core/src/abi.rs)
and [C smoke test](../tests/test-core/smoke.c) stay independent.
`mise run bindings:check` matched the vendored header and native C
layouts. All six [oracle scenarios](compatibility.md#phase-3-retroarch-oracle)
passed against RetroArch 1.22.2 (`69a4f0e`, macOS ARM64). Those fixtures
don't cover port gameplay or validate handwritten Vulkan layouts.

- **Failed runs.** [RetroArch](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1895)
  treats shutdown as a stop. The existing private marker tells Retroflux
  when a run failed. Send it at the guarded run boundary, including a caught
  panic, failed live update or pending context failure. Still request shutdown
  if the marker is declined. With saving disabled, a [panicking export](../apps/retroflux/tests/saves.rs)
  used to exit successfully. It now fails through the loader; genuine shutdown
  still permits final saves. Lab conformance requires continued stepping,
  so its rejection alone doesn't distinguish these cases.
- **Feedback.** GB and Dreamcast use `MotorState`. Disconnect stops motors
  outside the machine. `AvSink` can now invalidate a cached start, including
  after an unconfirmed stop. The GB MBC5 test exercises both motors through
  the loaded cdylib: disconnect, step and reconnect at unchanged strength.
  This tests virtual controller routing, not physical hotplug.
- **Storage.** Use the same exact cell transfers in native battery and RTC
  operations, temporary snapshots and GBA's cartridge mirror. A wrong-sized
  GBA destination previously received a prefix. Keep cartridge size policy
  local (mGBA `26b7884`, `retro_get_memory_size`); don't infer a protocol from
  the size. Lab conformance passed with GB's generated test cartridge and
  a candidate release export: 60 frames, 8 KiB save RAM, state continuation,
  reset and reload. That cartridge doesn't exercise RTC.
- **Drives.** Genesis and PSX use [fixed SDK drives](sdk-discs.md).
  Initial selection ends at the first step **or successful state restore**.
  The export registers during init and consumes a remembered index/path at
  load. The loader and frontend support switching and remembered discs;
  Lab doesn't drive tray changes. The older options remain usable.
  Genesis uses `OptionUpdate::changed` to ignore resends. Missing later
  files fall back to disc one only for startup hints. Malformed images
  still fail, even when the remembered path matches. Synthetic Sega CD
  tests cover declined registration, legacy and extended tables and reload.
  PSX keeps retries and status commands, suppresses stale selections and
  models the lid separately from the selected slot. Only an open tray with
  no selection needs a new bit in the existing snapshot byte. Synthetic
  tests cover selection, empty close, restore and boot overrides. The real
  PSX export handoff requires private media and wasn't run.

[Subsystems](../crates/retroflux-libretro-export/tests/subsystems.rs),
[cheats](../crates/retroflux-libretro-export/tests/cheats.rs) and
[editable playlists](../crates/retroflux-libretro-export/tests/discs.rs)
have tested author, native and generated ABI paths. None of the nine ports
uses them. Keep those documented integrations without promoting them to
required session methods or claiming frontend controls.

The nine ports and starter now pin SDK and Lab `c86a574`. All nine
port checks passed, including the corrected PSX drive IRQ snapshot and
malformed Genesis media regressions. The published starter built and
passed conformance. The eight CPU matrix entries agree on that pin;
no private acceptance, physical controllers or new gameplay were used.

**Separate Neo Geo lead.** MVS reset executes a hidden interval like FBNeo
`88e7f4a` (`retro_reset` → `ForceFrameStep`). Its backup mirror synchronizes
only around ordinary frames. Test restoring a changed card immediately
before reset, reads during that interval and publication of writes on the
next step. Resolve the [immediate preservation requirement](export-conformance.md)
before changing the reset contract.

## Retained packages and follow-ups

The source review covers all 42 original packages. The nine machines
and their exports use **14 shared packages** across their production
graphs, including optional backends. All 14 have had a cross-port pass.
Count the NES workspace's separate `tools/export-host` as a host: it
brings in the loader (`libretro`) and `archive`, neither of which ships in
the NES core. Host-only packages below are outside this pass. The last
column lists open verification work, not completed tests or known failures.

### SDK and player boundary

Before separating repositories, assign code by purpose. The SDK should
let authors build, debug and verify cores without the player. Retroflux
should own playing games: devices, pacing, save policy, presentation and
application behavior. A test importing one type isn't a reason to move
a whole playback package.

- Trace [test-host](../crates/retroflux-test-host/src/lib.rs)'s recorders,
  scripted input, AV history and unpaced stepping into Pulse and the GB
  and NES parity tests. Move the device-free operations to existing SDK
  owners where possible, not copies of the audio, input, video and runtime
  crates. Keep one implementation when the player needs the same operation.
- [Comparison](../crates/retroflux-compare/src/capture.rs) needs software
  pixels and rotation, not a presenter. Preserve the exact normalization
  shared with playback and check it against recorded comparisons.
- Keep one libretro loader for Lab and the player. Separate reference-core
  execution and offscreen verification from presentation. Check optional
  paths too: [Lab](../apps/retroflux-lab/Cargo.toml) enables GLES, and the
  [loader](../crates/retroflux-libretro/Cargo.toml) currently reaches video
  through GLES and both video and GPU transport through its GPU feature.
  Disabling those paths isn't a clean separation.

Prove the boundary in the SDK checkout: build and test the SDK, Lab,
starter and ports without player packages, then run the frontend against
that same SDK. Check fixtures, release tooling and bundled Pulse as well as
Cargo dependencies. Keep live consumers on published pins during the move.

### Contracts and playback

| Package | Decision and evidence | Next proof before changing behavior |
| --- | --- | --- |
| `core` | Keep. Runtime, loader, Lab and frontend can handle host I/O and session traits without implementing an emulator. | Verify feedback refresh across physical remaps and hotplug. |
| `sdk` | Keep. All nine implement `Emulator`. Genesis and PSX expose fixed drives; keep spin-up and legacy commands local. | Investigate Neo Geo reset storage ordering before changing the shared contract. |
| `libretro-export` | Keep. Export failures and feedback cleanup belong at the ABI boundary, not in nine machines. | Replay a real PSX handoff through both controls with authorized media. |
| `libretro` | Keep. Frontend sessions, Lab peers and port parity tests load dynamic cores. Offscreen hardware tests also use it. | Check negotiation, ownership and failure paths against the header, pinned RetroArch and a real export. |
| `libretro-sys` | Keep. The loader and export share generated declarations without depending on each other. | Verify handwritten Vulkan layouts against C headers on supported targets. |
| `runtime` | Keep. Desktop persistence and frontend saves share file ownership, recovery and rotation. [Interruption tests](../crates/retroflux-runtime/src/save/tests.rs) use disposable saves. | Compare bounded stepping and recovery across headless and interactive hosts. |
| `player` | Keep. The frontend worker controls playback on the session thread, independently of devices and the event loop. Remove the unused mutable feedback accessor; the host still forwards feedback. | [Test pause, advance and resume](../crates/retroflux-player/tests/playback.rs) alongside redraw and shutdown across hosts. |
| `input` | Keep. Hosts use physical sources; the test host uses scripts. Both answer device, port and control queries. | Compare disconnect, remap, analog normalization and motor routing; scripts don't establish physical behavior. |
| `audio` | Keep. Playback, theme sounds and the handheld probe only open the default device. Remove unused CPAL enumeration and ID selection. Miyoo uses `StereoReader` with a different transport. | Check resampling, starvation and drift in simulation before device tests. Guest DSP stays independent. |
| `gpu` | Keep. Loader and presenter share frame transport. Linux external images and macOS Metal sources are platform-specific. | Verify synchronization and explicit readback on each supported platform. |
| `video` | Keep. Comparison and test-host consumers need software frames without a device. Desktop presentation also needs shaders. | Check duplicates, scaling, previews, menus and paused redraw. Apply the [presentation gate](hardware-bench.md#presentation-gate). |

RetroArch [passes a configured device or null](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/audio/audio_driver.c#L9476-L9508)
to its output driver. That's host policy, not a libretro requirement. Retroflux
has no device picker. The two Rust open functions now omit the leading
`None` argument; default-device negotiation and ALSA fallback are unchanged.

### Applications and independent boundaries

| Package | Decision and evidence | Next proof before changing behavior |
| --- | --- | --- |
| `library` | Keep. Browser, frontend and desktop use catalog or content operations independent of player and UI. | Check invalidation and large collections; the [ES-DE oracle](../crates/retroflux-library/tests/oracle.rs) requires a separate executable. |
| `browser` | Keep. The frontend consumes asynchronous navigation, history and artwork. A headless test target exercises cancellation and stale reads without a window or GPU. | Check late results after navigation and bounded shutdown on blocked storage. |
| `theme` | Keep despite one application caller. The [compiler suite](../crates/retroflux-theme/tests/compiler.rs) and ES-DE comparison run independently of frontend rendering. | Test traversal limits, unsupported elements and diagnostics. Compiling a theme doesn't establish visual parity. |
| `ui` | Keep. Frontend and handheld share widgets with optional drawing backends. | Exercise focus, scrolling and large lists across layouts without OS or core policy. |
| `frontend` | Keep. Desktop, Android and handheld use one application. [Dependency checks](../tools/check_frontend.py) keep host details outside it. | Test equivalent selection, launch, lifecycle and input facts with the application matrix. |
| `window` | Keep. Desktop uses redraw deadlines, fullscreen and pending frames. Standalone examples exercise the event loop without the desktop launcher. | Check coalescing and redraw; don't move application decisions into the window. |
| `retroflux` | Keep. The desktop binary also owns headless commands and native versus exported Pulse checks. | Compare interactive launch choices with the other hosts, not with headless policy. |
| `android` | Keep. Native activity and JNI require a separately packaged cdylib. | Check trusted resources, lifecycle and packaging; an APK structure check isn't a device run. |
| `handheld` | Keep. Two binary targets share launch and session code but use different device transports. | Verify packages, context ownership and suspend on hardware. |
| `lab` | Keep. All nine wrappers install or select the standalone binary. Lab owns process isolation and loader negotiation; native tools share comparison, not the CLI. | Test worker rejection and diagnostics independently of in-process comparisons. |
| `pulse` | Keep. Native player and desktop comparisons need the reference machine without exported symbols. | Check atomic restore and advertised timing against the same machine through the loader. |
| `pulse-libretro` | Keep. The separate cdylib provides real loader, packaging and oracle inputs. | Check the requested hardware feature on both sides of the export. |
| `test-core` | Keep. The raw ABI fixture can return invalid AV, short pitch and failed restores that a proper SDK export should prevent. | Run [Lab rejection tests](../apps/retroflux-lab/tests/conformance.rs) with isolated scenarios. |
| `oracle` | Keep. The independent tool checks observations from both frontends and both test libraries. The export's trace feature isn't the judge. | Reproduce the six scenarios with the pinned binary before changing expected observations. |
