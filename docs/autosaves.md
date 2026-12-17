# Battery autosaves

By default, Retroflux saves battery RAM and real-time clock (RTC) data on
clean exit. To also save during windowed play, pass a positive whole number
of seconds:

```sh
retroflux run --core "$core" --autosave-interval 60 "$game"
```

This updates the usual `.srm` and `.rtc` files, not a backup or a save-state
slot. Save in the game as usual: Retroflux can only copy data the core has
already put in those regions. Loading an older state can roll back that data
at the next autosave. To explore a state without updating battery files,
omit the interval and use `--no-save-ram`.

The flag conflicts with `--headless`, option or controller inspection, input
recording or replay, and `--no-save-ram`. Without content, with a zero frame
budget, or if the core exposes neither region, no autosaves are scheduled.
Copies and disk writes happen between steps and can briefly interrupt play
on slow storage.

## What survives an interruption?

Completed autosaves remain on disk even if the session later crashes or
teardown fails. Progress since the last successful save can be lost. Clean
exit still captures the final data before unload and publishes it only after
successful teardown.

Retroflux keeps each [save lock](architecture.md#save-ram) throughout play.
Unchanged bytes are not rewritten. Before replacing a file, Retroflux checks
it against the last successful write, or the startup copy for the first
write. Don't edit, move or delete saves or locks during play.

An autosave failure stops play. What happens next depends on the failure:

- **Publish error** (including a file conflict): Retroflux still attempts the
  normal exit saves, including any requested state.
- **Core read error:** Retroflux skips further core reads, including exit
  captures of RAM, RTC and any requested state.

Each file is replaced atomically, **not the pair**: RAM may already be saved
when RTC fails. A directory sync error can also occur after replacement.

## Verify saves without a game or display

From the checkout, run:

```sh
mise run saves:check
```

This is separate from the [Lab battery probe](suites.md). The tests create
fresh temporary working and save directories and launch new processes with
local diagnostic cores. The CLI checks RAM alone, RTC alone and both together.
The SDK guest reports its machine counter and both battery counters **before**
each step. After saving a slot, advancing the battery and loading the older
slot, only the machine counter should rewind. Another cold launch verifies
that the newer battery data survived. The RTC counter measures persisted
bytes, not elapsed time or clock accuracy. Other cores may include battery
data in their own snapshots.

The autosave test runs the frontend's windowed playback loop in a test
process with no display, sound or gamepads. It makes the first checkpoint
due immediately, then checks what the next process sees:

- **lost-exit:** the completed checkpoint survives, not the final unsaved step.
- **reject-ram:** both attempts to replace RAM fail; the exit RTC save succeeds.
- **interrupt-ram / interrupt-rtc:** the process exits after syncing the staged
  file but before replacing it. The interrupted file stays old; when RTC is
  interrupted, RAM is already new.
- **after-rtc:** a simulated directory sync failure reports an error **after**
  replacement. The new file is visible; this does not prove power-loss durability.

The publication probe is enabled for debug tests only. Failure labels identify
seed, fault or resume; report the failed test and phase, not save files or
storage contents. The separate native-window test is skipped by this command.
