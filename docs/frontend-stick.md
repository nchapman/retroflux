# Stick to D-pad and feedback

In the pause menu, choose **Controls**, select the player, then set **Stick to
D-pad**. The default is **Off**. Save the settings for the game or emulator
as usual. The mapping affects gameplay, not library navigation.

- **Left** or **Right** adds directions beyond half travel. As soon as the
  game reads either stick on that port, conversion stops at the next input
  poll for the rest of the session. Analog button pressure doesn't count.
- **Left (forced)** or **Right (forced)** keeps converting even for analog
  games. The selected stick reports neutral axes; the other remains available.
- Physical buttons remain usable. Holding a stick diagonally adds two
  directions. Keyboard focus loss clears pending held inputs.

[RetroArch 1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L1887-L1905)
distinguishes automatic and forced modes and [tracks stick queries per virtual
port](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L6497-L6502).
Retroflux switches at the poll boundary instead of changing a response in
mid-snapshot. The [input tests](../crates/retroflux-input/src/live.rs) cover
query order, both sticks, multiple ports, force, digital overlap and release.

## What rumble support means

RetroArch [maps a port to a driver](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/input/input_driver.c#L4568-L4588).
Retroflux only advertises the interface for a capable AV sink. The
[loader tests](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/input.rs) distinguish
synchronous sink acceptance from worker requests, which cannot promise
physical delivery. Both paths respect a known user limit. The
[gamepad adapter](../crates/retroflux-input/src/gamepads.rs) checks connected
slots and force-feedback support before starting a motor and drops stale
effects on disconnect. A Lab trace is not evidence of a motor moving.
The interactive [playback worker](../crates/retroflux-frontend/src/playback/worker.rs)
uses `Player::new` without a feedback sink, so it does not advertise physical
rumble, even if a controller is connected. No physical motor test was run.
