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

For emulator cores, follow the [porting guide](port-verification.md#recommended-path)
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

What makes a collection portable? The [LessUI instructions](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/skeleton/BASE/README.md#L292-L305)
describe text lists of ROM paths. The [launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher.c#L376-L401)
uses a shared filename map and skips the alphabet index. Its
[directory indexing](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/directory_index.c#L184-L240)
can hide or rename entries and sort renamed lists. Retroflux restricts
[listed paths](../crates/retroflux-library/src/tests/collections.rs) to
eligible games beneath the configured root, not arbitrary files or tools.
These are source observations, not binary comparisons.

Should catalog articles remain at the end of a game title? Pastime’s
[display-name tests](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/pastime/tests/test_display_name.c#L68-L86)
put English articles first, including before subtitles. Its
[scan tests](https://github.com/nchapman/Pastime/blob/1350fa06ef939fcfdf76e6a48b1344e5b6a35317/pastime/tests/test_scan.c#L578-L626)
distinguish display labels from article-free sort keys and preserve aliases.
LessUI’s [letter jumps](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher_utils.c#L16-L37)
also use the sort key. These are source observations, not binary comparisons.

How many recent games should fit, and how is a thumbnail associated
with a game? LessUI's [launcher](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher.c#L521)
keeps 24 entries. Its [file conventions](https://github.com/lessui-hq/LessUI/blob/0a55d5c1f1235572426329d68437fb7da944d24b/workspace/all/launcher/launcher_file_utils.h#L80-L90)
describe a sibling `.res` directory and appending `.png` to the complete
filename. Retroflux independently uses first-frame history, local relative
paths and a bounded, asynchronous PNG reader.

How do display conventions affect game identity? Building on the filename
maps and sort keys described above, Retroflux treats local aliases and
numeric ordering prefixes as [listing metadata](../crates/retroflux-library/src/tests.rs).
They don't select an emulator or change a physical path. The
[libretro disk API](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h#L7389-L7407)
notes that editing an M3U may change which image an index identifies.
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
  The [vendored header](../crates/retroflux-libretro-sys/libretro.h) is unchanged,
  SHA-256 `469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da`.
  Its MIT license and copyright (C) 2010–2024 The RetroArch team are preserved
  in the header. Retain that notice when redistributing the declarations.
- Run `mise run bindings:generate` with libclang installed. The
  [script](../tools/bindings.sh) verifies the hash, runs bindgen-cli 0.72.1 on
  `retro_.*` functions, their referenced types, legacy and modern core option types
  (including `retro_core_options_update_display_callback` and its callback typedef),
  pixel formats, save/system/video RAM and RTC, serialization quirks, savestate context, region, language, messages, log,
  timing, throttle state and modes, execution phase, performance callbacks and
  SIMD flags, input, the rumble interface and its effect enum, content-info types,
  `retro_hw_render_callback` and its callback typedefs and `retro_hw_context_type` constants,
  `retro_disk_control_callback`, `retro_disk_control_ext_callback` and their callback typedefs,
  selected device IDs, all environment constants and `RETRO_API_VERSION`.
  It generates a numeric command-name lookup and keeps the declarations
  and typed export table without bindgen's loader.
  Ordinary builds use the [checked-in result](../crates/retroflux-libretro-sys/src/bindings.rs).
- Run `mise run bindings:check` on the target host. It regenerates in a temporary
  directory, checks for drift and uses a [C11 probe](../crates/retroflux-libretro-sys/layout.c)
  to compare sizes, alignments and field offsets with Rust. Review any ABI update
  alongside the header, hash, probe, loader and independent C fixture.

### Optional host queries

[Decision tiers](compatibility.md#optional-libretro-features-by-decision-difficulty)
use RetroArch 1.22.2 (`69a4f0e`) as a **source** reference. The
[environment tests](../crates/retroflux-libretro/src/loader/environment.rs)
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
  Retroflux has no configured fallback. Live playback keeps the last negotiated
  rate [even when stepping without audio](../apps/retroflux/src/windowed/transport/tests/recovery.rs).
  Desktop input recordings don't pin a device, so neither recording nor replay
  advertises a device rate. We have no configured display target.
  Do not infer [JIT permission](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3518-L3528) from the OS:
  the [header](../crates/retroflux-libretro-sys/libretro.h#L2537-L2544)
  calls for verification.
- [Performance interface](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2588-L2602):
  compare [timers](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/features/features_cpu.c#L159-L263),
  [CPU flags](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/features/features_cpu.c#L598-L777),
  [registration and logging](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L365-L401) and
  [conditional counting](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1327-L1349).
  [Retroflux](../crates/retroflux-libretro/src/loader/perf.rs) uses monotonic
  nanosecond ticks and a conservative feature subset. It updates counters
  even with logging off and retains no core pointers for printing.
- [Disc labels](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L242-L268) and
  [paths](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/disk_control_interface.c#L465-L480) are optional.
  [Tests](../crates/retroflux-libretro/src/loader/disc/tests.rs) cover
  unavailable metadata and interface changes during a query.
- [Execution phase](../crates/retroflux-libretro-sys/libretro.h#L2494-L2504)
  is newer than this RetroArch pin. Follow the header: a recorded input
  stream does not turn ordinary runs into corrected-input replays.

### Libretro host and SDK export cross-check

Source comparison with RetroArch 1.22.2 (`69a4f0e`), not a claim of binary
parity. The linked tests use local fixtures without external games.
The separate macOS ARM64 `oracle:capture` and `oracle:compare` run passed
all six [existing scenarios](../tests/compatibility/README.md). Those
assertions do not cover every callback below.

- **Controller lifetime.** The [header](../crates/retroflux-libretro-sys/libretro.h#L1512-L1515)
  requires a deep copy. RetroArch [copies only ports](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L2801-L2842)
  and [looks up choices later](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/command.c#L1252-L1268).
  The [export test](../crates/retroflux-libretro-export/tests/controllers.rs)
  reproduced a use-after-free under AddressSanitizer. Keep choices and strings
  until replacement or deinit. For input polling, retain the [base-ID rule](../crates/retroflux-libretro-sys/libretro.h#L126-L130)
  rather than [masking subclass bits](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L1864-L1866).
- **AV updates.** The [environment probe and restore](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L533-L554)
  can occur inside a driver restart (see release observations below). The
  [export](../crates/retroflux-libretro-export/tests/geometry.rs) answers
  no-content probes without replacing the live environment or borrowing
  emulator state. The [windowed timing test](../apps/retroflux/src/windowed/transport/tests/recovery.rs)
  checks manual steps and resume against the [reference interval reset](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7217-L7243).
- **Content.** [Override registration and queries](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3391-L3431)
  are paired by the [ABI](../crates/retroflux-libretro-sys/libretro.h#L2227-L2246).
  Follow the [selected member's extension](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L832-L904)
  and [archive identity](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_content.c#L530-L630).
  [Our tests](../crates/retroflux-libretro/src/content.rs) keep ambiguous
  archives rejected rather than picking the alphabetically first member.
- **Core options.** RetroArch [replaces the option manager](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1483-L1684)
  and [preserves pending edits during visibility reads](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L8274-L8290).
  [Retroflux](../crates/retroflux-libretro/src/loader/options/tests.rs)
  defers [core-triggered display refreshes](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L1710-L1737)
  until the frame returns. It honors the [invalid-default rule](../crates/retroflux-libretro-sys/libretro.h#L8917-L8922)
  rather than substituting the first choice.
- **States.** Report [normal context](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L3149-L3182),
  not runahead or rollback. RetroArch [passes the exact size](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/tasks/task_save.c#L424-L434),
  but the [ABI permits reusing a larger buffer](../crates/retroflux-libretro-sys/libretro.h#L10015-L10039).
  The [export](../crates/retroflux-libretro-export/tests/persistence.rs)
  writes just the state prefix and requires an exact SDK payload on restore.

### macOS OpenGL Core

RetroArch [Cocoa GL context selection](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers_context/cocoa_gl_ctx.m#L372-L417)
uses 3.2 and 4.1 Core profiles and can share contexts with the display.
[Flycast fbe185a](https://github.com/flyinghead/flycast/blob/fbe185a064750d94dea8d6a81657a1a89b49d1a9/shell/libretro/libretro.cpp#L2099-L2136)
requests Core on Apple, normally 3.2 but 4.3 for its optional order-independent
transparency renderer. Neither profile selection nor display sharing is a
libretro requirement. Retroflux chooses CGL 4.1 for the common framebuffer
path, rejects higher requests and reads back without a shared display.
This also works in a Lab worker without a Cocoa window.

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
  calls, all zero strength. [Tests](../crates/retroflux-libretro/src/loader/input.rs)
  check worker delivery without sharing host pointers. No physical feedback verified.
- Can [PipeWire buffering](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/audio/drivers/pipewire.c#L680-L725)
  block? The synchronous path can wait for space. This doesn't establish
  glitch-free audio. Retroflux keeps native pacing and tests bounded waits
  between steps and [opening bursts](../crates/retroflux-audio/src/sound/tests.rs).

The [Vulkan header](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h)
at the same pin as libretro.h has SHA-256
`8c17fe6647069e22779cc5126cef43f8f5f0c83debf2ca2726385b5c8f493f9d`,
MIT, copyright (C) 2010–2020 The RetroArch team. The Linux and macOS
[negotiation subset](../crates/retroflux-libretro/src/loader/vulkan/abi.rs)
and shared [render interface](../crates/retroflux-libretro-sys/src/vulkan.rs)
are handwritten, not generated or vendored. [LP64 assertions and device tests](../crates/retroflux-libretro/src/loader/vulkan/tests.rs)
cover the negotiation prefixes and render interface. A temporary C layout
probe used the public header with LP64 Vulkan handle/structure stand-ins,
not an installed Vulkan SDK. No frontend implementation code was imported.

### Hardware frame transfer cross-check

Source comparison against RetroArch 1.22.2 (`69a4f0e`), not a new binary
comparison. See [hardware transfer](architecture.md#hardware-transfer-and-effects).

- **OpenGL.** The [callback](../crates/retroflux-libretro-sys/libretro.h#L7178-L7193)
  specifies attachments and origin, not initial pixel values. RetroArch
  [clears its target](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L1732-L1779)
  and [samples its texture](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/drivers/gl3.c#L3804-L3846).
  We also clear, but our CPU path reads the core's framebuffer in its context.
  The [packing test](../crates/retroflux-libretro/src/loader/hardware/tests.rs)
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
  For bottom-up images, we copy into a reusable private image first and flip
  with one nearest blit between matching optimal RGBA8 UNORM images. This
  avoids per-row copies without blitting from a core-defined format.
  RetroArch [rotates frame fences](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1306-L1333);
  libretro requires [safe sync-index reuse](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro_vulkan.h#L400-L451),
  not a CPU stall on every new frame. We rotate three producer slots and
  wait before publishing the next index. A transfer barrier orders reuse
  of the shared mailbox and scratch image on the producer queue; external
  semaphores order access by the two devices. The [Vulkan benchmark](hardware-bench.md#vulkan-transfer-benchmark)
  reports the slot wait separately.
  [Device tests](../crates/retroflux-libretro/src/loader/vulkan/tests.rs)
  change views on one image; [presentation tests](../crates/retroflux-video/src/presenter/tests.rs)
  check midtones and shader input for linear and sRGB targets.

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

For offscreen rendering Retroflux normally [loads before opening the window](../apps/retroflux/src/windowed.rs).
The [negotiated Vulkan device](../crates/retroflux-libretro/src/loader/vulkan/context.rs)
has no presentation surface. The GL context is offscreen and the presenter
may retain a texture across steps. Normal GPU transfer costs one producer
copy or blit, one display copy, and a separate ready signal submission after
release. Bottom-up Vulkan adds the scratch copy. The mailbox, scratch and
up to five display textures are reused at stable dimensions. External FD
support and matching device and driver IDs are prerequisites, not libretro
requirements.

A direct path needs a window-aware startup option **before** negotiation.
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
follows it with Retroflux's WGSL effects and GameScreen. A retained,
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
issue them. See the [C reproduction](../tests/test-core/smoke.c). Only authored
assertions and provenance are tracked, not external binaries or raw traces.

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
  [hotkeys][keys]. [Binding tests](../apps/retroflux/src/controls/tests.rs)
  also cover the Retroflux policy that an explicit game binding takes
  precedence over a conflicting shortcut.
- With the same fixture settings, config saving off, stdin commands enabled,
  `pause_nonactive = false`, Pulse memory content and `--max-frames 20`,
  send FRAMEADVANCE three times then PAUSE_TOGGLE during playback. Use
  VERSION replies between commands to observe the fixture's run count.
  Playback stopped at 8 runs, stepped to 9 then 10, and continued after
  resume. Pulse still polled input and submitted audio on manual steps.
  The process exited successfully. This checks command behavior, not
  physical key events, audio-device buffers or equivalence of frame limits.
  See [pause and step][step] and [paused audio output][audio].
  Retroflux [tests](../apps/retroflux/src/windowed/tests.rs) count one
  recording input per actual step and [flush queued sound](../crates/retroflux-audio/src/sound/tests.rs).
- Known differences: the release defaults to pausing when inactive and
  confirming keyboard exit. Retroflux currently clears game input on focus
  loss without pausing and exits on one Esc. Do not infer full frontend
  parity from the matching shortcuts.

**Additional windowed controls.** Exported settings confirm H for
reset, Space/L for toggle/hold fast-forward, F2/F4 for save/load, F6/F7
for slot selection and F9 for mute. Source observations and [Retroflux choices](cli.md#windowed-shortcuts):

- [Keyboard reset][reset] shares the quit confirmation setting. When
  paused, [reset and successful state load][refresh] request different
  refresh intervals before pausing again (eight frames and one respectively).
  Retroflux requires a second H within three seconds, but never
  advances automatically on reset or load while paused.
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
