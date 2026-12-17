# RTC verification: separate saved bytes from time

**Decision:** keep the SDK's storage contract and the libretro ABI unchanged.
A clock-sensitive route needs a reproducible source of time on **both** sides
before it can establish deterministic oracle parity. Restoring RTC bytes alone
cannot do that. Do not change the system clock or intercept arbitrary core calls.

## What to do today

1. Identify the pinned emulator's clock source for this configuration. Check
   the port too. Use an existing deterministic core option if available and
   pin its effective value. A core can read wall time without exposing RTC
   memory, or expose RTC memory without reading wall time.
2. Replay each side against itself from fresh storage. Repeat at different
   host times, including across a guest-visible clock boundary. Compare all
   agreed channels, including any output indirectly affected by the clock.
   Two quick matches within one second do not establish clock control.
3. Record the source, settings, times tested and first difference in the
   port's handoff. If a required clock is uncontrolled, mark **deterministic
   verification blocked** and retain the observed match or mismatch. Don't
   attribute it to the port until the external input is accounted for. Never
   drop a channel to get a pass. Lab reports the actual comparison; it cannot
   detect arbitrary wall-clock reads or assign this classification for you.

A [full-context replay](suites.md#check-lifecycle-transitions) restores RAM,
RTC and machine state in one worker. A [disk resume](autosaves.md) checks the
bytes between launches. Neither rewinds host time. Normal user playback keeps
its existing RTC behavior, including any offline progress the core models.

## If a port needs a controlled clock

First prove the problem with a generated guest. Then prototype an opt-in time
source **in the port**, shared by the native machine and its test export. Use
the same machine constructor and an explicit test configuration, not a new
libretro callback, global time override or SDK interpretation of RTC bytes.
Keep the production time source as the default. Label test builds separately;
an instrumented reference is not the pinned production binary.

- **Fixed:** return the chosen epoch on every read. This isolates persistence,
  not ticking behavior.
- **Simulated:** start at the chosen epoch and advance by exact emulated time,
  retaining fractional ticks across steps and rate changes. Use the machine's
  clock, not nominal FPS, elapsed benchmark time or callback count. Pause and
  model deliberation advance nothing. Apply explicit elapsed-time jumps only
  at recorded boundaries, including offline intervals between launches.
- **Lifecycle:** reset does not restart time. For deterministic continuation,
  restore the test clock and its fractional phase to the checkpoint before
  replay. This is a harness operation, not permission for a state load to
  overwrite newer host-owned battery bytes. In a user-style rewind test keep
  the current time and persistent data instead. Report which was tested.

If this becomes shared tooling, version the clock policy in the **experiment**
metadata, not the controller recording. Pin the epoch, units, advancement rule,
jumps, reset and restore semantics, and required capability per side. Report
requested and effective sources separately, including `uncontrolled` and
`unknown`. Reject unsupported requirements before claiming parity. Existing
recordings and locks retain their original meaning: no implied clock control.

## Test plan before adopting an API

Use a small generated program that latches a clock value into observable RAM,
crosses a rollover and signals completion. Keep it in the port repository.

| Experiment | Required evidence |
| --- | --- |
| Fixed epoch, different host times | Native and exported runs produce identical latch values and outputs; the controlled reference reproduces its own run. |
| Simulated time | Split and combined budgets agree across a rollover. Pauses and reset add no time. An explicit elapsed interval advances exactly once. |
| Checkpoint replay | Restoring the simulated timeline reproduces the continuation; state-only load preserves newer persistent bytes. |
| Fresh launch | With the same saved bytes, compare zero and nonzero offline intervals. Verify byte transfer independently of elapsed-time behavior. |
| Uncontrolled reference | Keep raw comparisons and report missing control, even if the two observations happen to match. No automatic fallback to a different reference or channel set. |
