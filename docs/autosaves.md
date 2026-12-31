# Battery saves and recovery

Save in the game as usual. Retroflux can only copy battery RAM (`.srm`) and
real-time clock data (`.rtc`) that the core has already updated. These files
are separate from [manual slots and automatic resume](library.md#launch-games).
Loading an old state can roll back battery data at the next save.

The [library worker](../crates/retroflux-frontend/src/playback/worker/saves.rs)
checks for battery changes when pausing and on clean exit. Quit normally
and let the library return before closing the application. A [headless run](cli.md#saves-and-states)
saves on clean exit, not on a timer. Use `--no-save-ram` to explore a state
headlessly without updating the battery files.

## What survives an interruption?

Progress since the last successful write can be lost. Retroflux keeps each
[save lock](architecture.md#save-ram) throughout play. Unchanged bytes are
not rewritten. Before replacing a file, Retroflux checks it against the last
successful write or the startup copy. Don't edit, move or delete saves
during play.

Each file is replaced atomically, **not the pair**: RAM may already be saved
when RTC fails. If the folder can't be synced after replacement, Retroflux warns
and continues: the save is written, but a power cut could still undo it.

## Recovered saves

If the final save can't be written, for example because another program changed the
file during play or the core changed its size, Retroflux leaves that file alone and writes your progress to a new
file beside it, such as `Game.srm.recovered`. The error names it. Later ones are
numbered. If the folder itself can't be written, the file goes to the system's
temporary folder, which can be emptied at any time. To use one, quit the game, move the current `.srm` somewhere else and
rename the recovered file to `Game.srm`. Retroflux never deletes these files.

## Recovery at launch

Before replacing an existing full image, Retroflux saves one previous
checkpoint alongside it (`.srm.prev` or `.rtc.prev`). These files include a
checksum; don't use one as a raw save. The `.rtc` files are in `States/`, since each
emulator has its own clock format. When renaming a save, rename its
`.prev` file to match. Back up the directory separately:
one older checkpoint on the same device can't protect against card failure.

- **Missing file:** the core initializes that region as usual.
- **Zero-byte regular file:** Retroflux warns and uses the verified previous
  checkpoint for that region. If there isn't one, it warns and uses the
  core's initial data. The empty file isn't replaced until a successful
  checkpoint or exit save. An unreadable or invalid previous checkpoint
  stops this recovery rather than risking your data.
- **Shorter mGBA or Genesis Plus GX file:** RetroArch saves only the memory that
  these games use. Retroflux fills the rest as the core expects.
- **Any other nonempty file of the wrong size:** startup stops without changing the
  file. This can happen after switching emulators. Keep a copy before investigating. The CLI's `--no-save-ram` skips
  both regions for that run.

Full-size raw files have no checksum. Retroflux can't tell whether their
contents were already damaged when it made the previous checkpoint. A valid
primary still works if the previous checkpoint is damaged; Retroflux warns
and leaves that backup untouched.

## Verify saves without a game or display

From the checkout, run the headless [save](../apps/retroflux/tests/saves.rs)
and [state](../apps/retroflux/tests/states.rs) tests and launcher resume tests:

```sh
mise run saves:check
```

Both this task and `mise run check` run `saves:recovery` with the debug-only
storage simulator. It injects failures on either side of rename and truncation
during staging. These tests check which images survive; they don't simulate
the durability of a physical storage device after power loss.

Unlike the [Lab battery probe](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/suites.md), these tests check files across
processes with local diagnostic cores and temporary directories. They cover
save restoration, opt-out and failure handling. Persisting RTC bytes doesn't
establish clock accuracy.
