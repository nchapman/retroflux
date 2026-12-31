# Core options and diagnostics (P16)

Keep visibility callbacks out of `retro_run`. Keep English and an unset
username until there are explicit preferences. Console diagnostics are a
fallback, **not** on-screen notification support.

Evidence: Retroflux `1cf69a3` plus the release probes below, compared with
[RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
at source. No paired RetroArch execution, game or physical display test.

## Replacing definitions

The [loader](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/options.rs) builds a new
owned table before replacing the live one. This is a recovery policy for
readable but malformed input, not protection against invalid native pointers.
Cores still owe the frontend terminated arrays and strings and should keep the
option count stable on re-registration per the [header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L2332-L2390).

| Registration | Result |
|---|---|
| Null command payload, any registration version | Clear options and categories. |
| Bad legacy row (e.g. missing separator, empty choice, invalid UTF-8), missing required US or v2 definitions pointer, or table without a terminator in 4,096 slots | Reject the whole replacement. Keep old values, visibility and pending notifications. |
| Modern table with invalid required text, choice or unmatched default | Skip that option. Commit the remaining table **even if empty**. A null first value in v1 ends the table; in v2 an empty choice list invalidates that row. |
| Duplicate option or category key, missing category | First valid definition wins. An unresolved category leaves its option at the top level. |

A successful replacement starts visible and clears both the game update and
pending display refresh. It retains the callback, previously returned strings
and preferences. Apply a saved raw value only if still valid; otherwise use
the declared default (first choice for legacy). Don't infer registration
success from a v2 return value: it reports category support for valid input.
The loader returns false for structurally rejected input. The [SDK export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/ffi/metadata.rs)
doesn't retry a valid v2 submission as legacy just because categories are off.

RetroArch [tears down the old manager](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1483-L1684)
even when it cannot install a replacement. It [starts at index zero](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L990-L1030)
when no modern default matches. Prefer the [ABI's ignore rule](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L8916-L8922)
over silently choosing a different value.

## When visibility changes

- The shared [worker](../crates/retroflux-frontend/src/playback/worker/settings.rs)
  applies an edit or all restored defaults, refreshes without stepping, then
  [publishes a snapshot](../crates/retroflux-frontend/src/playback/worker/transport.rs).
  Hidden options remain queryable. The [pause menu](../crates/retroflux-frontend/src/pause/tests.rs)
  uses labels for display, returns raw values and dismisses a vanished picker.
- In the [loader probes](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/options/tests.rs),
  `slow → normal → fast` made zero callbacks inside the frame and one after
  return. Writing `fast` again added none. A malformed legacy replacement
  preserved the queued pass; a valid replacement cancelled it. A shutdown
  request suppressed the pass. [Dispatch](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/callbacks.rs)
  also requires the frame call to succeed.
- A callback read doesn't acknowledge the game's `GET_VARIABLE_UPDATE`;
  polling doesn't either. A game `GET_VARIABLE` does. Corrections made by the
  callback can queue a later pass, not a recursive call. RetroArch's menu build
  [requests refresh in the setter](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L1710-L1737)
  and [restores the prior update flag](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/retroarch.c#L8274-L8290).
  Deferral avoids reentering a running core. Revisit only for a demonstrated
  need for same-call visibility.

## Language, identity and messages

**Language.** `GET_LANGUAGE` overwrote a French sentinel with English. With
both null and populated `local` tables, v1 and v2 retained US text; v2 kept
`Video Mode`, `On` and default `1` despite conflicting local fields. The
[contract](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L1590-L1617) allows the
configured language to differ from the OS. It can affect emulated firmware,
not just menu text. Don't silently derive it from each host. With a shared
language preference, record it for reproducible runs and follow RetroArch's
[key-based merge](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/core_option_manager.c#L322-L550):
fall back per missing string and match labels by raw value, retaining US keys,
category assignments, choices and defaults. Test partial translations and
font coverage before advertising another language.

**Username.** `GET_USERNAME` succeeded and replaced a non-null sentinel with
null. This is the defined core-default path, like [RetroArch without a configured name](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1984-L1999).
Don't expose an OS login or infer identity from a path. A future player alias
should be opt-in and owned by the session for the lifetime of the C pointer.

**Messages.** The [console probe](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/diagnostics.rs)
checked stderr with debug both off and on. Interface v1 accepted literal
legacy text and emitted one warning each for OSD-only, log-only and all-target
progress messages. No duration, priority or progress bar reached the UI.
RetroArch [separates destinations](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L1724-L1870)
and handles status separately from queued notifications and widget progress.
The existing [frontend overlay](../crates/retroflux-frontend/src/game/overlay.rs)
has one two-second notice behind reset confirmation. Feeding every core
message into that slot could overwrite save warnings and lose errors on exit.
Keep the console fallback until the shared frontend owns bounded, copied
notifications across load, play, pause and exit. Test log-only exclusion,
priority, status replacement, multiline text, legacy frames versus extended
milliseconds and expiry on paused redraws before enabling OSD across hosts.

## Scope and reproduction

[Native SDK options](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-sdk/src/options.rs) are declarations,
not the loader's dynamic registration interface. Native `FrameContext::message`
uses an optional [host sink](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-core/src/lib.rs); the native
probe received `mode unavailable` for 10 frames. The [export](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-export/src/ffi/callbacks.rs)
sent `wide` for 25 frames via legacy `SET_MESSAGE`, not an extended message.
Neither proves a player saw a toast. [Lab diff](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/diff.md) can pin option values
per side; matching emulation output doesn't verify menu text or delivery.

```sh
export CARGO_BUILD_JOBS=2 CARGO_PROFILE_RELEASE_DEBUG=0
# In the Retroflux SDK checkout:
cargo test --release -p retroflux-libretro --lib -- loader::options:: loader::diagnostics::
cargo test --release -p retroflux-libretro-export --lib ffi::metadata::
cargo test --release -p retroflux-libretro-export --test software live_mode_rejection_acceptance_and_lazy_repeat
cargo test --release -p retroflux-test-host --test session rejected_changes_preserve_the_mode_and_optional_services_follow_sink_support
# In the player checkout:
cargo test --release -p retroflux-frontend --lib --no-default-features -- nested_picker_keeps a_refresh_clamps reset_confirmation_prompt
```
