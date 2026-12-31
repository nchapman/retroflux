# Paused playback (P6–P7)

The playback worker accepts `Command::Advance` while paused to run one
frame with neutral game input. Tests use this to inspect playback one
frame at a time. The pause menu does not expose this command.

## What changes while paused

- An advance takes one turn in the playback worker's command queue. It runs
  before the next advance, save or resume can be processed. The worker uses
  the player's single-step path and the normal video publication path. Each
  successful step wakes the UI even if the core repeats the previous image.
  Rapid steps can share a redraw, but not a core run. A failed step ends
  playback without retrying it or publishing an exit checkpoint.
- Samples go to the discard sink. Stepping neither opens a device nor waits
  for space in a retained stream. The core sees frame-stepping throttle at
  rate zero, not the fast-forward speed saved for resume. The negotiated
  device sample rate and the user's mute preference are independent of this.
- Confirmed **Reset** and **Load State** resume play only after the worker
  reports success for that request. A refused load leaves the menu open so
  you can try another slot. A core error during reset ends playback rather
  than resuming a failed session. Both operations retire the old
  image on success; the next normal frame supplies the new picture.
  Loading during play does not pause it.
- A fast-forward toggle issued while paused has no effect. A toggle already
  active before pause survives resume. Pausing clears momentary fast-forward,
  and releases are accepted even if the menu or a focus change intervenes.

## Contract and reference

The [libretro header](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro-sys/libretro.h#L9236-L9241)
specifies `RETRO_THROTTLE_FRAME_STEPPING` and rate zero for pause and single
steps. It does not require extra runs to refresh a menu.

[RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
uses a press edge and can enter pause from play (`runloop.c:6583–6593`). It
can also run a short burst for paused fast-forward (`runloop.c:6497–6507`)
and count down runs before pausing again (`runloop.c:7522–7528`). Its paused
load and reset paths request one and eight runs respectively
(`retroarch.c:3397–3403,3456–3461`). Its menu can request resume after
load (`menu/cbs/menu_cbs_ok.c:4834–4842`). Retroflux resumes after a
successful menu load or reset without hidden refresh steps.

## Verification

[Playback tests](../crates/retroflux-frontend/tests/playback.rs) inspect Pulse
pixels behind the menu, slot replacement, retained audio and focus loss.
The diagnostic core traces the throttle and reference interval from inside
runs, repeats an image and exercises failure with another step queued.
[Menu tests](../crates/retroflux-frontend/src/pause/tests.rs) cover touch,
key repeat, confirmation and compact layouts. These software tests do not
exercise physical audio devices or GPU surfaces.
