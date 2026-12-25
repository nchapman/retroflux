# Paused playback (P6–P7)

Open the pause menu and select **Frame Advance**. Each new press or tap runs
one frame with neutral game input. Holding the confirm button does not repeat the
action. The pause menu stays open over the latest game image. Use **Resume**
or close the menu to play again. This is a shared menu action, not a new
host-specific shortcut.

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
- Confirmed **Reset** and successful **Load State** retire the old live image
  without running the core. The backdrop stays blank until a new frame is
  available. The slot card rereads the saved thumbnail, not the backdrop;
  advancing does not overwrite a save. Loading during play does not pause it.
- A fast-forward toggle issued while paused has no effect. A toggle already
  active before pause survives resume. Pausing clears momentary fast-forward,
  and releases are accepted even if the menu or a focus change intervenes.

## Contract and reference

The [libretro header](../crates/retroflux-libretro-sys/libretro.h#L9236-L9241)
specifies `RETRO_THROTTLE_FRAME_STEPPING` and rate zero for pause and single
steps. It does not require extra runs to refresh a menu.

[RetroArch 1.22.2](https://github.com/libretro/RetroArch/tree/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576)
uses a press edge and can enter pause from play (`runloop.c:6583–6593`). It
can also run a short burst for paused fast-forward (`runloop.c:6497–6507`)
and count down runs before pausing again (`runloop.c:7522–7528`). Its paused
load and reset paths request one and eight runs respectively
(`retroarch.c:3397–3403,3456–3461`). Retroflux deliberately runs **zero**
frames for these operations. Only an explicit advance or resume moves time.

## Verification

[Playback tests](../crates/retroflux-frontend/tests/playback.rs) inspect Pulse
pixels behind the menu, slot replacement, retained audio and focus loss.
The diagnostic core traces the throttle and reference interval from inside
runs, repeats an image and exercises failure with another step queued.
[Menu tests](../crates/retroflux-frontend/src/pause/tests.rs) cover touch,
key repeat, confirmation and compact layouts. These software tests do not
exercise physical audio devices or GPU surfaces.
