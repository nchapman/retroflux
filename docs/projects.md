# Project-aware Retroflux Lab (Unix)

Use one `retroflux.toml` per emulator repository instead of a dispatcher
script. Cargo or mise still builds the candidate. Lab selects cases, checks
pins and runs the comparisons. It doesn't run project hooks, build arbitrary
code, download cores or change a release baseline.

[Start a new project](scaffold.md) or add the two files below to an existing
port. Use a Lab build with `suite list` support. Existing [explicit commands](suites.md)
with a positional plan or lock still work without any project files.

```sh
retroflux-lab suite list
retroflux-lab --local retroflux.local.toml doctor
retroflux-lab --local retroflux.local.toml suite run --fast
retroflux-lab --local retroflux.local.toml verify
```

`verify` here means **all gameplay acceptance locks**, not the port's entire
release checklist. It doesn't include compatibility, diagnostics,
lifecycle probes, generated tests or native benchmarks. No acceptance suites
is an error, not a pass.

## Two files, two responsibilities

Lab discovers the nearest `retroflux.toml` from the working directory upward.
Use `--project path/to/retroflux.toml` to choose one. The directory containing
the manifest is the project root. Unknown keys and unsupported versions fail.

**Commit `retroflux.toml`**. Here's a single-mode example. Replace the digest
with the actual SHA-256 of an independently trusted library. The reference
name and revision are descriptive; the digest is checked before execution.

```toml
version = 1

[project]
name = "my-port"
system = "Demo System"
workspace = ".retroflux" # default, relative to the project root

[reference]
name = "upstream"
revision = "pinned-build-id"
sha256 = "<64 hex digits>"

[modes.base]
content = "Demo System" # optional subfolder of paths.content
presets = "suites/gameplay/presets/base.json" # needed for generation
player = "model" # optional requirement: model, novelty or first
candidate_options = [] # optional array of unique KEY=VALUE strings

[suites.base]
mode = "base"
group = "acceptance"
plan = "suites/gameplay/acceptance/base.json"
pins = "suites/gameplay/acceptance/base.sha256"
workspace = "gameplay/base" # under project.workspace, not the plan directory

# Optional. Use measured coverage, not the latest passing count.
[suites.base.saves]
minimum_routes = 1

[transitions] # optional; defaults shown
host_owned_saves = true
replay_memory = ["system", "vram"]
replay_length = 60
```

**Ignore `retroflux.local.toml` and the private workspace.** Only an explicit
`--local FILE` authorizes native libraries. Lab never automatically reads a
local file from a checkout. Review the project, paths and actual binaries
before running anything. A checksum does not make an unknown core safe.
Both CLI file arguments resolve from the current directory; paths *in* the
local file are absolute or relative to the project root. The local file can
supply paths only, not options, checksums, endpoints or coverage overrides.

```toml
[paths]
reference = "/trusted/cores/upstream.so"
candidate = "target/release/libmy_port_libretro.so"
content = "/private/collections" # optional, used when preparing plans

[paths.firmware] # optional; quote filenames containing dots
"gba_bios.bin" = "/private/firmware/boot.bin"
```

Only files named in the [plan's firmware pins](suites.md#pin-firmware) are
read and staged, even if the local catalog lists other systems. No mapping
is inferred from a core option. Full `doctor` verifies the selected files;
`doctor --public` checks the plan without reading private firmware.
Project trials, `verify`, replay, lifecycle probes, minimization and bench
use the same selection. Native workload v1 and execution trace adapters
cannot convey firmware: Lab blocks those exports rather than silently
replaying a different boot.

`doctor` checks paths, reference digest, pins and presence of inputs without
loading a library. `suite list` also works before private inputs are installed;
read its pin status separately from the exit code. Neither proves parity.

For CI, run [`doctor --public`](doctor.md) without private assets. For release
preflight use `doctor --group acceptance` or `doctor --suite NAME` with
the trusted local file.

## Export inputs for a native benchmark

```sh
retroflux-lab suite workload --suite base --json
retroflux-lab suite workload --group compatibility --fast --json
retroflux-lab suite workload --case intro --json
```

Pipe stdout directly to the native benchmark or [register coverage runner](execution-coverage.md#replay-frozen-routes).
**Keep the output private**: it
contains absolute local paths. The default v1 export needs no local
configuration. Neither version loads an emulator or adapter. The selectors
follow `suite run` (default: acceptance). Selecting
a live suite, including through `--all`, blocks the entire export. Lab
validates all pins and the frozen plan for each selected suite, then checks
each selected recording's logical checksum, length and content identity
against the lock and actual content. Exit 2 with a diagnostic on stderr and
no workload on validation failure. Exit 0 means verified inputs, not gameplay
parity, benchmark timings or validation of any core binary.

By default the JSON object has `schema: "retroflux.workload.v1"`, `project` and a
nonempty `cases` array in suite selection and plan order. Each row contains:

- `suite`, `id` (use the pair as the stable key), `group`, `mode`;
- `recording`, `encoding` (raw or zstd), `recording_checksum`, `frames`;
- `content` (null for no content), `content_id`, `zip_member` (null for
  non-archives); and
- `reference_options` (resolved lock map) and `candidate_options` (mode's
  KEY=VALUE overrides, not resolved defaults). Don't apply reference
  options to the candidate.

For ZIP, 7z or `.zst` content Lab checks the member bytes using the loader's safety limits.
By default the archive must have one regular file. Otherwise pass e.g.
`--zip-extension gb --zip-extension gbc` to select the first matching member
by path, as playback does. Use that member, not the container bytes. Paths can contain
spaces; parse the JSON rather than splitting strings or evaluating shell text.
Open inputs and recheck identities before timing if files could have changed
since export. Use [recording replay](recordings.md) for both legacy and
compressed inputs.

### Opt in to native workload v2

```sh
retroflux-lab --local local.toml suite workload --suite base --v2 --json
```

Use `--v2` for intact arcade ZIP sets, single-file CHDs, firmware or
single-pad recordings. Firmware requires an explicit trusted `--local` file;
Lab reads only the plan's named files and verifies their sizes and BLAKE3
pins before emitting anything. Without firmware you can omit `--local`.
**Pipe this JSON only to a trusted local runner.** It contains private
firmware paths, not firmware bytes. Never commit or publish it.

For runners that require a continuing session, pass `--reject-shutdown`.
Lab rejects the selection if any frozen reference requested shutdown, even
on the last frame. The runner must still check its own steps.

`retroflux.workload.v2` keeps the v1 row fields and adds a `native` object:

- `kind` says what `content_id` identifies. `bytes` means an ordinary file;
  `member` means the exact expanded `zip_member` selected as above. A ZIP
  whose **whole-file** identity matches the lock is `intact_zip` instead:
  pass the entire set as bytes, without extracting a member. `chd` means
  hash the full file and load it by path, not into a byte buffer. This is
  only for standalone `.chd` images, not playlists or companion files.
  `none` means no content. Only `member` has a non-null `zip_member`.
- `single_pad` is a boolean checked against the recording. Apply the
  single-pad layout when true and the default layout otherwise. Explicit
  per-port controller overrides are unsupported and block export.
- `firmware` is an array of `{name, path, pin: {size, blake3}}` entries,
  empty when no files are pinned. Supply the verified bytes under `name`,
  not the source basename.

In `retroflux_test_host::workload`, use `read_checked(input, project, limits,
accept)` for v2. Accept only candidate options you will apply. Call
`route.open_checked(retroflux_archive::read_archive_member_exact)` for
`(Checked, Replay)` or `load_checked` for `(Checked, Vec<Frame>)`. Both
recheck the files, recording and layout before returning. The member resolver
receives the archive path, exact name and `max_content` expanded byte limit.
`Checked` contains `single_pad`, `firmware` (name to bytes) and `content`:
`CheckedContent::None`, `Bytes`, `IntactZip` or `Chd`. The latter carries a
path; the streamed image is bounded by `max_file`, not the in-memory
`max_content` limit. Keep files stable through core load and playback.
Use `read`/`read_with_options` and `open_member`/`load_member` only with v1.

## Add a suite

Keep the existing [JSON plan format](suites.md#prepare-a-private-plan).
Reference options and comparison channels belong to the plan, not a second
copy in TOML. Content and recording paths are relative to the suite's private
workspace. Project plans cannot use absolute input paths or `..`. For the
example above, install the approved inputs and `lock.json` in
`.retroflux/gameplay/base/`. Pin the approved public plan and private lock
using **project-root-relative** filenames. For example, after review:

```sh
shasum -a 256 suites/gameplay/acceptance/base.json .retroflux/gameplay/base/lock.json \
  > suites/gameplay/acceptance/base.sha256
```

Never update a pin just to accept a failed check. Lab requires both entries,
checks all listed hashes, rejects symlinked pin paths and checks that the
parsed plan matches the frozen one. The lock also pins the reference build,
content, controls and observations.

### Restore a missing approved lock

Prefer the original `lock.json` bytes. If unavailable, install the **exact**
recordings and content. With `--local` as above, run `suite inspect --suite base`
if there is no `review.json`, review that report, then run `suite freeze --suite base`.
Neither command replaces existing evidence. For a new audit of an installed
lock, use the [explicit inspection command](suites.md#review-then-freeze)
on the private plan and save the report separately.

Inspection collects evidence without requiring pins. On restoration, `freeze`
checks the reviewed plan and other pins before replay. It publishes a lock
only if the complete file matches the approved SHA-256. It tries today's
format first, then the older `movie` / `movie_checksum` layout with its
original internal checksum. No match means no new lock, even if a difference
looks cosmetic. Recover the original artifact or investigate the mismatch;
don't re-pin to make a check pass. New trials always use the current layout.

### Broader coverage and live diagnostics

Add further `[suites.NAME]` tables with `group = "compatibility"` for
additional frozen coverage. Use `group = "diagnostics"` for targeted probes
outside acceptance. Diagnostics are **frozen by default**: pin the plan and
lock just like acceptance. For example, [reviewed movie excerpts](suites.md#use-existing-recordings)
can exercise long gameplay sequences without extending the release gate.
Use distinct case IDs and separate suites for different reference options.

For [uncontrolled clocks](rtc-verification.md)
use a **live** diagnostic instead. Pin the public plan and every recording
directly in its SHA-256 manifest. It may share another suite's private input
directory. There is no lock or claim of deterministic parity.

```toml
[suites.clock]
mode = "base"
group = "diagnostics"
kind = "live"
reason = "Uncontrolled real-time clock"
plan = "suites/gameplay/diagnostics/clock.json"
pins = "suites/gameplay/diagnostics/clock.sha256"
workspace = "gameplay/extra"
```

## Select and report

Examples below assume the project root and a reviewed local file:

```sh
lab() { retroflux-lab --local retroflux.local.toml "$@"; }
lab suite run                             # acceptance
lab suite run --group compatibility
lab suite run --group diagnostics
lab suite run --all --json                # all groups, not lifecycle
lab suite run --suite base --case intro
lab investigate --case intro              # frozen replay + optional execution evidence
lab suite transitions --suite base
lab suite saves                           # acceptance suites with save targets
lab suite bench --suite base --trials 3   # candidate export, not a parity test
lab suite bench --suite base --paired --verify-first --trials 3
```

- [Investigate one frozen case](investigate.md) for bounded JSON evidence,
  adapter setup and the portable bus protocol.
- `--suite`, `--group` and `--all` are alternatives. `--fast` and `--case`
  are alternative filters. A bare `--case ID` searches **frozen suites only**,
  preferring a unique acceptance route. Resolve ambiguities with `--suite NAME`.
  For live observations explicitly select `--suite clock`, `--group diagnostics`
  or `--all`. A live-only ID without a selector exits 2.
- Add `--jobs 4` to `verify`, `suite run`, `suite transitions` or `suite saves`
  for [parallel verification](suites.md#parallel-verification) within each
  suite. The default is one case at a time.
- Project `run`, `verify`, `transitions` and `saves` attempt each selected
  suite. Exit **0** means matched, **1** a difference, **2** blocked or invalid.
  The highest code wins. Live outcomes are observations only. With `--json`,
  read `suites[].suite`, `group`, `kind`, `reason`, `exit_code` and `report`
  (the ordinary Lab report or an error). Configuration and selection errors
  can fail before a batch starts. Bench retains its own report format.
- [Transitions](suites.md#check-lifecycle-transitions) require reset and
  full-context replay on **every** route of a whole frozen suite. A subset
  omits those minimums. Choose `system`, `vram`, `save`, `rtc` or an empty
  list for replay memory and 1–3600 steps. Disabling host-owned saves probes
  ordinary state plus full-context replay instead. `suite saves` requires
  host ownership, discovers save changes, adds save memory and enforces the
  configured minimum separately for ownership, battery and full-context.
  Use an explicit lock for custom probe flags.

## Prepare a new trial

```sh
lab suite generate --mode base --trial pilot --case intro \
  --player model --endpoint "$DECISION_URL"
lab suite inspect --trial pilot
# Watch the recording and review the inspection before freezing.
lab suite freeze --trial pilot
```

Only choose a trusted model endpoint. Project generation requires both model
flags explicitly; it won't infer permission from a preset or `.env` file.
Without a player requirement or selection the offline default is novelty.
Respect the port's [player policy](port-verification.md#recommended-path).
Lab copies the preset (only the chosen case for a pilot) into
`<project.workspace>/trials/pilot/plan.json`. If needed, it can link `roms/`
to the mode's local collection. Install other collections manually. Use a
fresh trial name on retries. The inspection and lock are not overwritten.
Freezing a trial does **not** promote it; review the inputs, install them
under a permanent suite workspace and pin the approved experiment separately.

## Migrate an existing dispatcher

For example, the Game Boy port can map its existing artifacts without
renaming private directories or converting legacy recordings:

| Suite name | Mode | Group | Plan and pin stem under `suites/gameplay/` | Workspace | Save minimum |
| --- | --- | --- | --- | --- | --- |
| `dmg` | `dmg` | acceptance | `acceptance/dmg` | `gameplay/v1` | 1 |
| `cgb` | `cgb` | acceptance | `acceptance/cgb` | `gameplay/cgb-v1` | 5 |
| `dmg-extra` | `dmg` | compatibility | `compatibility/dmg` | `gameplay/v2` | — |
| `cgb-extra` | `cgb` | compatibility | `compatibility/cgb` | `gameplay/cgb-v2` | — |
| `rtc` | `cgb` | diagnostics (live) | `diagnostics/rtc` | `gameplay/cgb-v2` | — |

Use `.json` and `.sha256` for each stem. Preserve the Color model-player
requirement and the extra `dmg-roms/` link for Yellow.

1. **Build before replay.** Make the port's verification task depend on a
   fresh release build at `paths.candidate`. Lab hashes what it loads; it
   can't tell whether that binary reflects today's source.
2. Run both dispatchers on identical binaries. Compare all 11 acceptance,
   48 compatibility and two live routes, including selection, exit codes and
   first differences, not just totals. Compare transition and save coverage
   per lock. `suite saves` defaults to all configured acceptance save targets;
   use `--suite dmg` for the old single-lock default.
3. Retire only the dispatch code once the results agree. Keep the port's
   build, audit, native SDK benchmarks and release gates. Project `suite bench`
   times one candidate export by default. Add `--paired` to include the
   pinned reference and `--verify-first` to require a complete replay of each
   selected route before any timing. Both use the project mode's candidate
   options and the frozen reference options. See [benchmark reports](suites.md#benchmark-a-frozen-route).

This is a migration recipe, not a claim that the [Game Boy project](gambatte.md#compare-a-run)
has switched tools.
