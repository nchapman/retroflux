# Frontend source research and provenance

**Read [RetroArch source](https://github.com/libretro/RetroArch) as a normal
part of frontend engineering.** The goal is architectural independence,
not isolation from upstream code. Use it to understand design tradeoffs,
trace failures and learn how real cores interact with a frontend. There's
no need to exhaust black-box experiments before reading the implementation.

## How to use upstream code

- **Identify the contract.** The [libretro documentation](https://docs.libretro.com/development/cores/developing-cores/)
  and pinned [libretro header](#libretro-api-1) define the public interface.
  RetroArch shows one implementation, including version-specific choices.
- **Study the design.** Follow related code across subsystems. For example,
  when investigating a callback during teardown, trace registration, thread
  ownership and resource release together. Decide which lifetime guarantees
  Retroflux needs and where our Rust types can enforce them.
- **Implement for Retroflux.** Adopt useful ideas where they fit our
  [architecture](architecture.md). Do not copy, mechanically translate or
  vendor upstream code. Keep external checkouts outside this repository.
  Respect licenses, notices and the existing ABI generation rules.
- **Verify the decision.** For behavior we rely on, cite the relevant commit
  and source lines, explain the conclusion and add a focused test. Where
  practical, compare the same scenario on a pinned release and Retroflux.
  Distinguish source findings from observed results and note platform or
  configuration dependencies.

For emulator cores, follow the [porting guide](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/port-verification.md#recommended-path)
and read the pinned emulator's source directly.

## Evidence required for changes

- **ABI:** before generating bindings, record the header commit permalink,
  SHA-256, license, notices, generator version, inputs and regeneration command.
  Verify layouts independently against that header.
- **Behavior:** record the public contract, the scenario, the pinned frontend and
  core builds, the configuration and observable results. Separate required API
  behavior from optional capabilities and quirks.
- **Differences:** record [known differences from RetroArch](retroarch-differences.md),
  why the behavior differs, a regression test and what would justify revisiting
  it. A reference trace alone is not a specification.

## Frontend interaction references

Which order and controls make the game settings familiar on a small pad?
The [LessUI player at 0a55d5c](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player.c#L5523-L5568)
and [Pastime at 1350fa0](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/menu/drivers/pastime.c#L4744-L4763)
both group frontend, emulator, controls, shortcuts and saving in that order.
The [LessUI launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher.c#L1869-L1958)
uses horizontal paging, shoulder letter jumps and distinct tap/hold behavior
at list ends. These are source observations, not binary verification or ABI
requirements. Retroflux independently builds [its menus](ui.md) from its
own list state, core metadata and playback commands.

How is the game identified while paused? LessUI’s [short title](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/docs/images/screenshots/minui-menu-md.png)
and [long title](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/docs/images/screenshots/minui-menu-sfc.png)
screenshots show a black pill at the upper left that fits the game name
and ellipsizes when space runs out. The title, highlighted action and footer
share a 60-pixel height at 640×480. Retroflux uses the same proportions
with shorter pills to fit six actions instead of five.

How do the settings differ from the pause screen? At the same revision,
LessUI’s [font scale](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/defines.h#L199-L202)
uses 16:14:12:10 for pause, option label, value and help. Its
[option rows](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/ui_layout.c#L241-L246)
are roughly three quarters of a main pill. The
[settings screens](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player.c#L5852-L6076)
center compact lists horizontally as a group, use the full inner width
for core settings and highlight the label separately from its value.
The source starts rows below the header. Retroflux also centers short
lists vertically between its heading and help, retaining controller hints.

Where do extra actions and scrolling cues belong? LessUI’s
[launcher footer](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher.c#L2426-L2445)
groups navigation on the right and secondary actions on the left. Its
[options list](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player.c#L6053-L6067)
shows a centered marker at each edge with hidden rows. Retroflux uses
its own layout elements for both and also marks overflow in the library.

How many actions should appear at once? The [launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher.c#L2426-L2445)
chooses one secondary hint, rather than listing every shortcut. LessUI’s
[group layout](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/api.c#L1555-L1602)
and [badge sizing](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/common/ui_layout.c#L226-L238)
use at most two pairs per pill and a badge about two thirds of its height.
[Pause](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player_menu.c#L679-L685)
shows Back and Okay; [settings](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player.c#L6068-L6079)
instead center the current description along the bottom.

Which files identify a system or a game? Retroflux's [library](library.md)
uses [ES-DE at 0b2897d](https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed).
The Unix system definitions provide canonical IDs, display names, theme keys
and extensions. See the [notice](../crates/retroflux-library/NOTICE).
We traced SystemData's folder and gamelist discovery, FileData's names
and media paths, MetaData and GamelistFileParser's XML semantics, FileSorts
and CollectionSystemsManager's sort and inclusion rules. The
[library oracle](../tools/library-oracle/check.sh) exercises the actual
upstream gamelist and media code with temporary fixtures. Discovery,
[collections](../crates/retroflux-library/src/tests/collections.rs) and
[XML profiles](xml-contracts.md) have separate contract tests.

Retroflux keeps folder scans lazy, allows only physical regular game files
and uses local overrides rather than modifying the library. It stores up
to 24 first-frame recent paths locally. Desktop launch policy comes only
from trusted settings and installed defaults, not XML. The
[libretro disk API](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h#L7389-L7407)
notes that editing an M3U may change which image an index identifies.
RetroArch 1.22.2's [manual scanner](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_manual_content_scan.c#L451-L468)
removes entries named by an M3U from the generated library playlist. Its
[file browser](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/menu/menu_displaylist.c#L287-L359)
instead lists matching directory entries. We follow the library model on
every host, without changing explicit favorite or collection targets.
Retroflux [groups discs](../crates/retroflux-library/src/tests/)
only against eligible siblings in the current directory and keeps the
original playlist as the launch target. These are local browsing choices,
not ABI requirements or claims of binary parity.

## Provenance log

The native SDK and Pulse use original Rust code. The public Rust core-authoring
patterns in [libretro-rs at c7f414d](https://github.com/libretro-rs/libretro-rs/tree/c7f414d19d837921b8762656e53e7f1b8f892179)
were reviewed for design ideas (traits, scoped contexts and typed pixels), not
as an ABI specification or a source of frontend behavior.

### Libretro API 1

- Source: [libretro-common, commit ae22debd425c33fe355ac2e51d9a140d7e8b3fa6](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h).
  The [vendored header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h) is unchanged,
  SHA-256 `469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da`.
  Its MIT license and copyright (C) 2010–2024 The RetroArch team are preserved
  in the header. Retain that notice when redistributing the declarations.
- The [SDK generation and layout checks](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/clean-room.md#libretro-api-1)
  maintain the [checked-in declarations](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/src/bindings.rs).
  Review any ABI update alongside the header, hash, probe, loader and independent C fixture.

### Optional host queries

[Decision tiers](compatibility.md#optional-libretro-features-by-decision-difficulty)
use RetroArch 1.22.2 (`69a4f0e`) as a **source** reference. The
[environment tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs)
and [headless diagnostic](../apps/retroflux/tests/report.rs) test Retroflux,
not binary parity for these commands.

- [Directory queries](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2604-L2636) return null for unset
  paths. Store [performance hints](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1926-L1933) and
  [achievement declarations](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3007-L3016) as session metadata.
  The latter declares **core** support, not service availability.
- [Throttle state](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3223-L3320) reflects pause, current AV
  and applied speed. Our display-independent clock does not add a vsync cap.
  Below 1×, we report zero Hz to match [unlimited pacing](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L4452-L4471)
  rather than multiplying FPS by a fractional override.
  [Target rates](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3333-L3358) describe output, not input.
  RetroArch starts with a configured audio rate and [updates it after device negotiation](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L737-L746).
  Retroflux has no configured fallback. The [session](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs)
  accepts a host-supplied output rate; the [environment tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/environment.rs)
  distinguish that target from the presence of a live audio buffer. Headless
  recording and replay don't advertise a device rate. We have no configured display target.
  Do not infer [JIT permission](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3518-L3528) from the OS:
  the [header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2537-L2544)
  calls for verification.
- [Performance interface](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2588-L2602):
  compare [timers](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/features/features_cpu.c#L159-L263),
  [CPU flags](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/features/features_cpu.c#L598-L777),
  [registration and logging](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L365-L401) and
  [conditional counting](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1327-L1349).
  [Retroflux](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/perf.rs) uses monotonic
  nanosecond ticks and a conservative feature subset. It updates counters
  even with logging off and retains no core pointers for printing.
- [Disc labels](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L242-L268) and
  [paths](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L465-L480) are optional.
  [Tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/disc/tests.rs) cover
  unavailable metadata and interface changes during a query.
- [Execution phase](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2494-L2504)
  is newer than this RetroArch pin. Follow the header: a recorded input
  stream does not turn ordinary runs into corrected-input replays.

### Libretro host and SDK export cross-check

Source comparison with RetroArch 1.22.2 (`69a4f0e`), not a claim of binary
parity. The linked tests use local fixtures without external games.
The separate macOS ARM64 `oracle:capture` and `oracle:compare` run passed
all six [existing scenarios](../tests/compatibility/README.md). Those
assertions do not cover every callback below.

- **Controller lifetime.** The [header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L1512-L1515)
  requires a deep copy. RetroArch [copies only ports](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2801-L2842)
  and [looks up choices later](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/command.c#L1252-L1268).
  The [export test](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/controllers.rs)
  reproduced a use-after-free under AddressSanitizer. Keep choices and strings
  until replacement or deinit. For input polling, retain the [base-ID rule](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L126-L130)
  rather than [masking subclass bits](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L1864-L1866).
- **AV updates.** The [environment probe and restore](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L533-L554)
  can occur inside a driver restart (see release observations below). The
  [export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/geometry.rs) answers
  no-content probes without replacing the live environment or borrowing
  emulator state. Compare the [session frame-time reset](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs)
  with RetroArch's [reference interval reset](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7217-L7243).
- **Content.** [Override registration and queries](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3391-L3431)
  are paired by the [ABI](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2227-L2246).
  Follow the [selected member's extension](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L832-L904)
  and [archive identity](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L530-L630).
  [Our tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/content.rs) also pick the
  alphabetically first matching member.
- **Core options.** RetroArch [replaces the option manager](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1483-L1684)
  and [preserves pending edits during visibility reads](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L8274-L8290).
  [Retroflux](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/options/tests.rs)
  defers [core-triggered display refreshes](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L1710-L1737)
  until the frame returns. It honors the [invalid-default rule](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L8917-L8922)
  rather than substituting the first choice.
- **States.** Report [normal context](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3149-L3182),
  not runahead or rollback. RetroArch [passes the exact size](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_save.c#L424-L434),
  but the [ABI permits reusing a larger buffer](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L10015-L10039).
  The [export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/tests/persistence.rs)
  writes just the state prefix and requires an exact SDK payload on restore.

### Interactive core selection

RetroArch 1.22.2 (`69a4f0e`) reads supported extensions and checks files
and archive members in [core_info.c](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_info.c#L2208-L2236).
Retroflux [tests](../crates/retroflux-frontend/src/emulators/resolver/tests.rs)
cover the same candidate order across equivalent installation layouts.
We use optional bounded sidecars only as negative hints for automatic direct
files in trusted user installations. They cannot add an ID, authorize a path,
or eliminate a core based on a container suffix. Explicit preferences still
take priority. This is application policy, not a libretro requirement.

### Playback and input boundary checks

Source comparison with [RetroArch 1.22.2 at 69a4f0e](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576).
The checks below use simulated input, clocks, audio and the repository's
diagnostic core, not external games or a paired RetroArch run.

- **Timing.** `runloop.c:7217–7243` discards timing history when locked.
  The [frame-time contract](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L1106-L1110)
  calls for the reference interval while stepping. The [loader test](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/session.rs)
  covers consecutive steps, resume and the return to wall time.
- **States.** `runloop.c:7943–7947` supplies the payload length to the core.
  The [variable-size quirk](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L5300-L5305)
  concerns changes within a session. [Fresh-session tests](../apps/retroflux/tests/states.rs)
  cover both size directions and a core rejecting a larger payload.
- **Input.** `input/input_driver.c:920–960` prefers axis travel with a
  full-scale digital fallback. [Live input](../crates/retroflux-input/src/live.rs)
  preserves trigger pressure through remapping and recording. Focus is host
  policy (`runloop.c:6540–6541`, `gfx/drivers_context/sdl_gl_ctx.c:372–382`).
  [Desktop](../apps/retroflux/src/launcher/host.rs) ignores inactive keyboard
  events; [SDL](../apps/retroflux-handheld/src/host.rs) rechecks keyboard
  focus on restore without requiring mouse focus on a handheld.
  Unlike the focus-based toggle in [pause and step][step], waking the
  [standalone handheld](handheld.md#standalone-power-shutdown-and-paused-boot)
  restores input without dismissing Pause. This is player policy, not a
  libretro requirement.
- **Audio.** `audio/drivers/coreaudio.c:97–112` supplies silence on a
  shortfall. Our [queue tests](../crates/retroflux-audio/src/queue.rs)
  distinguish a transient request from a sustained period outside the
  supported range. The two-request cutoff is Retroflux policy.
- **Archives.** `libretro-common/file/file_path.c:296–303` recognizes 7z
  and `tasks/task_content.c:820–864` selects a member when extraction is
  permitted. Our [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/content.rs)
  follows the same rule: only `block_extract` prevents extraction, even if the
  core lists the archive's extension. Compare
  `libretro-common/file/archive_file_7z.c:192–245` (open and extract by
  index) with our [7z decoder](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-archive/src/seven_zip.rs).
  Retroflux selects the first matching file, in the order of
  [`content_archive_choose_name`](https://github.com/libretro/RetroArch/blob/4e4390822b7833800dceb8ac7ee0899ad6e77669/tasks/task_content.c#L1311-L1335), before decoding its block and streams only
  that file to the host.
- **Zstandard.** RetroArch [5ebd916](https://github.com/libretro/RetroArch/blob/5ebd91638e0570a974509cb881c52ff4e85e222d/libretro-common/file/archive_file_zstd.c)
  treats `.zst` as a one-member archive, names the member by removing the
  suffix and rejects frames without a stated size. Our [decoder](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-archive/src/zstandard.rs)
  does the same. We also select cores by the original extension.
  Extracted files from every archive format keep the member's filename, as in
  RetroArch's `file_archive_extract_cb` (`libretro-common/file/archive_file.c`).
  The 1.22.2 release predates this: it passes the compressed file to every core.

### macOS OpenGL Core

RetroArch [Cocoa GL context selection](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_context/cocoa_gl_ctx.m#L372-L417)
uses 3.2 and 4.1 Core profiles and can share contexts with the display.
[Flycast fbe185a](https://github.com/flyinghead/flycast/blob/fbe185a064750d94dea8d6a81657a1a89b49d1a9/shell/libretro/libretro.cpp#L2099-L2136)
requests Core on Apple, normally 3.2 but 4.3 for its optional order-independent
transparency renderer. Neither profile selection nor display sharing is a
libretro requirement. Retroflux chooses CGL 4.1 for the common framebuffer
path and rejects higher requests. A Metal display can share an IOSurface
with CGL without sharing a GL context. CPU readback still works in a Lab
worker without a Cocoa window.

### Linux hardware playback

Targeted comparison: RetroArch 1.22.2, commit
[`69a4f0e`](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576),
signature-verified Arch Linux x86-64 package 1.22.2-6. Isolated profiles,
one player, Intel Mesa, Flycast `fbe185a` (SHA-256
`98e2c354ce31af14f745d851785bdcd17c8d1950080e0e08f18e0ff8c90cd92d`),
Crazy Taxi 2 (USA) CHD, built-in REIOS, neutral startup only. A temporary
adapter observed public ABI calls, not internal core state.

- What triggers VMU discovery? [Device selection](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/command.c#L1220-L1275)
  and [startup order](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L8068-L8091)
  suggested checking every port. The trace showed joypad, none, none, none;
  Flycast queried expansion settings during the fourth assignment before
  frame one. Omitting D or B+C prevented discovery. The
  [player tests](../apps/retroflux/tests/report.rs) check default assignment,
  overrides and no synthetic option update. This policy is not an ABI rule.
- Can hardware output stay on the GPU? The [GL target](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L1707-L1785)
  and [texture presentation](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3779-L3855)
  show direct sampling is possible. The binary used shared EGL contexts.
  Both Intel GL Core and Vulkan reached the VMU screen. With [API switching](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2226-L2336)
  enabled, Flycast honored the GL preference; a false preference result
  still led to a Vulkan attempt. Retroflux uses an independent
  [offscreen transfer](architecture.md#hardware-transfer-and-effects).
- Are [rumble requests](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L4568-L4588)
  owner-only? In 420 frames the adapter saw 8 owner calls and 409 worker
  calls, all zero strength. [Tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/input.rs)
  check worker delivery without sharing host pointers. No physical feedback verified.
- Can [PipeWire buffering](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/drivers/pipewire.c#L680-L725)
  block? The synchronous path can wait for space. This doesn't establish
  glitch-free audio. Retroflux keeps native pacing and tests bounded waits
  between steps and [opening bursts](../crates/retroflux-audio/src/sound/tests.rs).

The [Vulkan header](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h)
at the same pin as libretro.h has SHA-256
`8c17fe6647069e22779cc5126cef43f8f5f0c83debf2ca2726385b5c8f493f9d`,
MIT, copyright (C) 2010–2020 The RetroArch team. The Linux and macOS
[negotiation subset](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/abi.rs)
and shared [render interface](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/src/vulkan.rs)
are handwritten, not generated or vendored. [LP64 assertions and device tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/tests.rs)
cover the negotiation prefixes and render interface. A temporary C layout
probe used the public header with LP64 Vulkan handle/structure stand-ins,
not an installed Vulkan SDK. No frontend implementation code was imported.

### Hardware frame transfer cross-check

Source comparison against RetroArch 1.22.2 (`69a4f0e`), not a new binary
comparison. See [hardware transfer](architecture.md#hardware-transfer-and-effects).

- **OpenGL.** The [callback](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L7178-L7193)
  specifies attachments and origin, not initial pixel values. RetroArch
  [clears its target](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L1732-L1779)
  and [samples its texture](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3804-L3846).
  We also clear, but our CPU path reads the core's framebuffer in its context.
  The [packing test](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/hardware/tests.rs)
  checks that [Apple byte stride](https://registry.khronos.org/OpenGL/extensions/APPLE/APPLE_row_bytes.txt)
  can't override tight rows, [Mesa inversion](https://registry.khronos.org/OpenGL/extensions/MESA/MESA_pack_invert.txt)
  can't reverse them unexpectedly, and core state is restored.
  On Linux the interop blit leaves an already correct read FBO and color
  attachment alone. [SignalSemaphoreEXT](https://registry.khronos.org/OpenGL/extensions/EXT/EXT_external_objects.txt)
  (§4.2.4) flushes the GL stream itself.
- **Vulkan.** The [interface](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h#L314-L343)
  requires a transfer source and supplies the image view description.
  RetroArch [passes the current view and format to its filter chain](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L4844-L4863).
  Our display device can't sample that view directly. A format-converting
  blit uses the image, not the view, and can decode sRGB midtones. We copy
  compatible 32-bit color texels and interpret channel order per refresh.
  On Linux, for bottom-up images we copy into a reusable private image and flip
  with one nearest blit between matching optimal RGBA8 UNORM images. This
  avoids per-row copies without blitting from a core-defined format.
  RetroArch [rotates frame fences](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1306-L1333);
  libretro requires [safe sync-index reuse](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h#L400-L451),
  not a CPU stall on every new frame. On Linux we rotate three producer slots and
  wait before publishing the next index. A transfer barrier orders reuse
  of the shared mailbox and scratch image on the producer queue; external
  semaphores order access by the two devices. The [Vulkan benchmark](hardware-bench.md#vulkan-transfer-benchmark)
  reports the slot wait separately.
  On macOS, [MoltenVK 1.4.2](https://github.com/KhronosGroup/MoltenVK/blob/v1.4.2/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm#L5043-L5075)
  returns the underlying Metal texture for a requested image. We explicitly
  opt our mailbox into export at creation and retain that texture, not a
  core-owned view. Bottom-up transfers reverse destination rows in the copy.
  A Vulkan fence precedes the Metal copy, whose completion gates mailbox reuse.
  [Device tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/tests.rs)
  change views on one image; [presentation tests](../crates/retroflux-video/src/presenter/tests.rs)
  check midtones and shader input for linear and sRGB targets.

### Handheld Vulkan presentation

RetroArch [69a4f0e's display context](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_context/khr_display_ctx.c#L134-L166)
selects a fullscreen Vulkan surface without a desktop window. Its
[display enumeration](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1046-L1208)
checks modes, supported displays and plane alpha. These are host choices,
not libretro requirements. For [BaseOS 9ec61bc4's fbdev WSI](https://github.com/pvaibhav/BaseOS/blob/9ec61bc4e829acc2b619063d4eb0bc12c6fd8de5/drivers/vulkan/patches/0001-panvk-vk-khr-display-on-fbdev.patch)
we require an exact upright mode and use the plane's own index, not the
display's index in its support list. Rotation belongs to the driver.

Unlike native Wayland core presentation, this device belongs to the event
thread. wgpu 31 doesn't import an arbitrary SDL or display-plane surface.
The [swapchain](../apps/retroflux-handheld/src/vulkan/swapchain.rs) copies
the composed image on the same queue. Each copy waits on acquisition before
signaling that image's present semaphore. Bounded polling retires the
previous copy before recycling the acquire semaphore. Offscreen GLES
hosts can still [try the default EGL display](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/egl_common.c#L476-L522)
when surfaceless EGL is unavailable. Handheld gameplay uses the matching
native API instead.

### Handheld driver selection and frame lifetime

Source trace for the SDL2 handheld, not a device result. RetroArch
[1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/video_driver.c#L2240-L2332)
and [909983a](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/video_driver.c#L9559-L9665)
both distinguish the configured video driver from the driver a hardware
core needs. The links below use the latter revision, including its newer
swapchain recovery logic.

1. **Offer a preference, not a commitment.** The [libretro query](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/libretro-common/include/libretro.h#L2029-L2051)
   writes the preferred API. Its boolean says whether alternatives are
   possible, not whether the menu is using that API. RetroArch [enables
   switching by default](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/config.def.h#L208).
   It [checks each request](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/runloop.c#L3641-L3765)
   against build support and switching policy. Refusing one request lets
   the core try another API or its own pixel fallback.
2. **Match the driver to the accepted request.** On a GLES build, [GLES
   maps to the GL driver family](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/video_driver.c#L3062-L3088).
   During a [staged launch](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/retroarch.c#L10905-L10934),
   RetroArch preserves the new request across teardown of the old drivers.
   It initializes video before [calling the core's reset hook](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/retroarch.c#L2020-L2072)
   and [restores the saved preference on unload](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/retroarch.c#L5049-L5060).
   This is frontend policy, not a requirement to reload the core.
3. **Keep hardware frames on their producing device.** GL [attaches textures
   to core framebuffers](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers/gl2.c#L3008-L3013)
   and [skips the software upload](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers/gl2.c#L9580-L9603).
   Vulkan [negotiates with the surface available](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/common/vulkan_common.c#L2151-L2180),
   [samples the core view](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers/vulkan.c#L19658-L19697)
   and [orders core commands, composition and synchronization](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers/vulkan.c#L20599-L20688).
   This says nothing about copies inside the OS display driver.
4. **Distinguish repeats from invalidation.** A [cached redraw](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/video_driver.c#L10287-L10368)
   reuses the last image without a core step. Software pointers can be
   borrowed beyond the callback. Before [core reset](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/runloop.c#L12876-L12896),
   RetroArch retires cached data. [Vulkan drops the old view and uses black](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers/vulkan.c#L9779-L9809)
   until a new image arrives.

**Vulkan discovery and recovery.** RetroArch [enumerates Vulkan devices
and selects by index](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/common/vulkan_common.c#L1080-L1161).
That is not a hardware-only policy. Retroflux rejects CPU renderers,
but [wgpu 31 can hide hardware before selection](https://github.com/gfx-rs/wgpu/blob/c1581b33f57e9fa48a2fa9dcaa2f7d367abd4951/wgpu-hal/src/vulkan/adapter.rs#L2571-L2589):
the [PanVK revision used by BaseOS](https://github.com/pvaibhav/BaseOS/blob/9ec61bc4e829acc2b619063d4eb0bc12c6fd8de5/drivers/vulkan/SOURCES)
[reports zero conformance on Mali-G31](https://github.com/OursCodeur/mali-panvk/blob/436f09104872d06b3d68775c4284e1ffae9af5b4/src/panfrost/vulkan/panvk_vX_physical_device.c#L799-L818).
Diagnose enumeration separately from surface or first-present failure.

RetroArch's display context [presents, then acquires for the next frame](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/drivers_context/khr_display_ctx.c#L197-L211).
It [retries a stale acquisition once](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/common/vulkan_common.c#L5111-L5142)
and [avoids rebuilding on every suboptimal present](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/common/vulkan_common.c#L8102-L8121).
An acquired image abandoned before submission still has a pending signal:
[consume it with a queue wait](https://github.com/libretro/RetroArch/blob/909983abd88a0d316ed058a681557ae237c92b68/gfx/common/vulkan_common.c#L4889-L4951).
Device idle alone doesn't wait for an unconsumed acquire signal.

**Retroflux implementation.** The [SDL host](../apps/retroflux-handheld/src/host.rs)
keeps the library presenter for software games. A hardware request goes to
the [event thread](../apps/retroflux-handheld/src/drivers.rs) during loading.
It supplies a GLES share group or retires the old swapchain before lending
the window to the [negotiated Vulkan device](architecture.md#hardware-transfer-and-effects).
Only the event thread calls SDL window APIs. A direct display plane is chosen on the
worker with the candidate physical device. Neither route replays a game
step or successful device negotiation. On exit the host cancels outstanding
requests before joining the worker and releases its window afterward.
The [Vulkan library presenter](../apps/retroflux-handheld/src/vulkan.rs)
acquires before selecting a publication, retries missed swaps and reports
only successful presents.

### Direct presentation on Linux

At the [1.22.2 pin](#linux-hardware-playback), RetroArch
[selects the GL hardware attachment](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3788-L3827)
as filter input, accounting for the allocated size separately from the active
region. The [GL driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3204-L3245)
handles resize and destroys GL resources before the context. Vulkan creates
[the surface before the device](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1710-L1719),
[recreates the swapchain when needed](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1761-L1805),
[combines core commands and drawing under one fence](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L5153-L5235)
and [waits idle before swapchain teardown](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L2581-L2615).
Neither API requires a separate full-frame transport copy in that path.

For offscreen rendering, the [launcher](../apps/retroflux/src/launcher/host.rs)
keeps presentation separate from the libretro device.
The [negotiated Vulkan device](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/context.rs)
has no presentation surface. The GL context is offscreen and the presenter
may retain a texture across steps. Normal GPU transfer costs one producer
copy or blit, one display copy, and a separate ready signal submission after
release. Bottom-up Vulkan adds the scratch copy. The mailbox, scratch and
up to five display textures are reused at stable dimensions. External FD
support and matching device and driver IDs are prerequisites, not libretro
requirements.

Direct presentation needs access to the window **before** negotiation.
Adopting an arbitrary core-created device after the fact does not meet
[wgpu-hal 31.0.1's device contract](https://docs.rs/wgpu-hal/31.0.1/wgpu_hal/vulkan/struct.Adapter.html#method.device_from_raw):
queue family, enabled extensions and features must be known and compatible.
A core can also submit through its own queue lock. The presenter would have
to participate in that lock and finish all uses of a borrowed image before
its sync index returns. A freely retained wgpu texture is not such a borrow.

RetroArch's [GL3 driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L4096-L4135)
and [Vulkan driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/vulkan.c#L4839-L5019)
run intermediate effects and the viewport pass before drawing the menu.
This ordering is a frontend choice, not a requirement of libretro.
The [Wayland renderer](architecture.md#hardware-transfer-and-effects)
follows it with Retroflux's WGSL effects and Clean overlays. A retained,
unfiltered image on the same device lets the session redraw or capture
after the core reuses its source. The GL implementation isolates drawing
state in a sharing EGL context. Vulkan retains submission resources by
sync index, separately from presentation waits and paused redraws.

### RetroArch 1.22.2, macOS ARM64

The [release pin and commands](compatibility.md#phase-3-retroarch-oracle) and
[reviewed observations](../tests/compatibility/README.md) use only the signed
release, public CLI and settings, and calls observed at our fixtures' ABI.
`retro_get_system_info` is permitted at any time by the header. During
`SET_SYSTEM_AV_INFO` we also observed nested environment probes. The fixture
answers those transient requests separately; Retroflux is not required to
issue them. See the [C reproduction](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/smoke.c). Only authored
assertions and provenance are tracked, not external binaries or raw traces.

### Paused cold launch

[RetroArch 1.22.2 polls input](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7143-L7153)
while paused and [redraws cached video](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7307-L7325)
instead of taking the normal core step. This is frontend policy, not an ABI
requirement or evidence that every core accepts a pre-step load. Our
[standalone trial](handheld.md#standalone-power-shutdown-and-paused-boot)
starts without a cached image. [Pulse](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse/src/lib.rs#L128-L145)
restores its column independently of rendering. The [playback test](../crates/retroflux-frontend/tests/playback.rs)
checks its run counter against the restored column and watches audio opens,
including a [standalone battery warning](handheld.md#standalone-low-battery-warnings)
before the first step. Like the cached redraw above, a notification needs
no core execution. The supervisor heartbeat and four-second overlay are
Retroflux policy, not a libretro callback.

### Desktop playback controls

Question: which keys and playback transitions should a desktop user expect?
These are frontend choices, not libretro ABI requirements. Research below
uses RetroArch v1.22.2, commit `69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576`.
The [input guide](https://docs.libretro.com/guides/input-and-controls/) lists
P twice; the [frame advance example](https://docs.libretro.com/guides/runahead/)
uses K. We checked the versioned defaults and the release rather than guessing.

**Release observations (macOS ARM64).** The pinned Metal executable had
SHA-256 `ed90b54434a2899de0ddbfed59f335255fb462c8691bd970a1a761ebb5656d65`;
the oracle Pulse export had SHA-256
`cb2891906b621d6ce59cfb5261b884b0d0594f5f6c035a237b72ac289759588c`.
These were separate local probes, not additions to the automated oracle.

- In an isolated home using [the fixture settings](../tests/compatibility/retroarch.cfg)
  with config saving enabled, run contentless Pulse for three frames. The
  resulting settings confirm P for pause, K for frame advance, F for
  fullscreen, right Shift for Select and no player-one keyboard defaults
  for L2/R2/L3/R3. F5, F6 and F11 belong to desktop menu, slot decrement
  and mouse grab respectively. See the pinned [pad defaults][pad] and
  [hotkeys][keys].
- With the same fixture settings, config saving off, stdin commands enabled,
  `pause_nonactive = false`, Pulse memory content and `--max-frames 20`,
  send FRAMEADVANCE three times then PAUSE_TOGGLE during playback. Use
  VERSION replies between commands to observe the fixture's run count.
  Playback stopped at 8 runs, stepped to 9 then 10, and continued after
  resume. Pulse still polled input and submitted audio on manual steps.
  The process exited successfully. This checks command behavior, not
  physical key events, audio-device buffers or equivalence of frame limits.
  See [pause and step][step] and [paused audio output][audio].

**Additional RetroArch controls.** Exported settings confirm H for reset,
Space/L for toggle/hold fast-forward, F2/F4 for save/load, F6/F7 for slot
selection and F9 for mute. See [Retroflux library playback](cli.md#windowed-shortcuts)
for the current desktop controls.

- [Keyboard reset][reset] shares the quit confirmation setting. When
  paused, [reset and successful state load][refresh] request different
  refresh intervals before pausing again (eight frames and one respectively).
- [Fast-forward][speed] distinguishes toggle and hold, lets the core inhibit
  switching and has separate audio policy. The release exported a zero
  ratio (unlimited), frame skipping enabled, and both audio muting and
  speedup disabled. Retroflux deliberately discards audio during accelerated play
  instead of trying to feed an unpaced stream to the device.

[pad]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/config.def.keybinds.h#L1345-L1456
[keys]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/config.def.keybinds.h#L1621-L1923
[step]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6540-L6636
[audio]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/audio_driver.c#L887-L916
[reset]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L5805-L5840
[refresh]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L3377-L3460
[speed]: https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L6707-L6771

## Save slot previews

How does the pause menu distinguish an empty slot from a save without a
thumbnail, and show which slot is selected? The [LessUI player preview](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/player/player_menu.c#L739-L784)
shows a framed, half-screen-width image on the right for save and load.
Missing images get a black field with distinct messages for those two cases.
A larger mark in a strip of dots below the image identifies the active slot.
These are source observations, not binary verification. Retroflux keeps its
six-action layout and numbers the selected slot.
