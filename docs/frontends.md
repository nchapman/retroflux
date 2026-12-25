# Build your own frontend

You can use the player without the launcher, the library without a player, or
just the UI toolkit. The stock application doesn't have a privileged playback
API. It adds desktop threading, configuration, a particular visual design and
rules about when to save. Start with a smaller host:

| Example | Run from the checkout | What it owns |
| --- | --- | --- |
| [Minimal player](../crates/retroflux-player/examples/minimal.rs) | `mise exec -- cargo run --locked -p retroflux-player --example minimal` | A native Pulse session and a simulated schedule. No devices, GPU or window. |
| [Library browser](../crates/retroflux-window/examples/library_browser.rs) | `mise exec -- cargo run --locked -p retroflux-window --example library_browser -- /path/to/ROMs` | A custom desktop window and read-only folder UI. No emulator is loaded. |
| [Custom player](../crates/retroflux-window/examples/custom_player.rs) | `mise exec -- cargo run --locked -p retroflux-window --example custom_player` | A single-threaded, silent Pulse viewer with an overlay, key bindings and an in-memory save. No ROM, plugin or launcher. |

The custom player uses **Space** to pause or resume, **Right** to step,
**Left** to reverse Pulse, **S** to capture and **L** to restore. Pass
`-- --smoke` to exit after eight presented publications. `mise run video:check`
includes this window and the offscreen UI and video readback tests.

## Own the session and the event loop

1. Create a [Player](../crates/retroflux-player/src/lib.rs) and keep its
   `FrameReceiver` wherever you draw. The player itself stays on the session
   owner thread. It doesn't spawn a thread, sleep or require the session to be
   `Send`. Use `with_feedback` to handle rumble, messages or AV negotiation.
2. For a native `NativeSession`, call `player.configure(session.av_info())`
   and check acceptance. For a trusted libretro core, start it with
   `player.host(&mut audio, &mut input)` so the initial mode and callbacks
   reach the same services as later steps. Loading native code and deciding
   whether it is safe to reuse remain application responsibilities.
3. Schedule a wake for `player.deadline()`. Call `tick` with the current
   monotonic time and your session, audio sink and input source. Early wakes
   do nothing. Each due tick executes at most one step and publishes the
   final image and geometry together. `tick.published` means redraw, not
   necessarily that the session is still running. Consume a final frame even
   when the step requests shutdown. A step or publication error is terminal.
4. Apply `Pause`, `Advance`, `Resume` and `Stop` between calls. Tick after
   each `Advance` to execute exactly one step and stay paused. A missing
   deadline means wait for input or finish; check `state()` to distinguish
   them. For a worker thread, use `retroflux_runtime::command_loop()` and
   pass the deadline to `wait`. Keep redraws separate from steps if display
   work may block. See the [stock worker](../crates/retroflux-frontend/src/playback/worker.rs).
5. Use the host directly between steps for optional session capabilities,
   such as reset or snapshots. Rebase with `restart` after a discontinuity.
   After a clean shutdown, capture eligible saves **before** unloading and
   publish after successful teardown. Don't resume a failed restore. See
   [storage](architecture.md#save-states) and [battery recovery](autosaves.md).

The player doesn't claim a slot, choose a save path or decide when to
resume. `retroflux_runtime::StateSlots` validates snapshots and can reject
ones older than battery files. [BatteryRam](../crates/retroflux-runtime/src/save/battery.rs)
supports fixed images, trimmed erased tails and changing visible prefixes.
Select the layout only when you know the adapter's storage behavior.

## Choose the services you need

- **Presentation:** For a software host, use `FrameReceiver::latest()` and
  `take_upload()` for tightly packed RGBA8. Keep the last image for redraws.
  With `retroflux-video/gpu`, consume a GPU texture lease with `take_texture()`
  or use the supplied `Presenter`. For an overlay, build the pipeline with the
  **target format** passed by `draw_composite`, not the source format from
  `gpu_context`. `Renderer::render_to_view` can submit a whole UI pass or you
  can [encode your own](ui.md#layout-and-drawing).
- **Input and sound:** Bring your own `InputSource` and `AudioSink`. Disable
  default features on `retroflux-input` and `retroflux-audio` to omit physical
  devices. `LiveInput<K>` accepts your own key type. For a device stream,
  [Sound](../crates/retroflux-audio/src/sound.rs) handles rate changes within
  a step and queue drift. If `pressure_delay(now)` requests a delay, call
  `player.restart(now + delay)` and wait instead of consuming input. Otherwise
  use `tick_with` to call `Sound::step` with the supplied host, mode and stall
  flag. Handle the step result separately from audio errors; don't step twice.
  Flush with `pause` on a discontinuity, `soft_reset` on a successful reset.
- **Browsing:** [retroflux-library](library.md#use-without-the-launcher) gives
  you blocking discovery and explicit library edits. For asynchronous navigation, artwork,
  favorites and history use [retroflux-browser](../crates/retroflux-browser/src/lib.rs)
  with a trusted local storage base separate from the ROM tree. Poll `update`
  while loading or saving. Render `listing()` and `index()` with your own
  widgets. `open` returns a game, not authorization to load an emulator.
- **UI and window:** [retroflux-ui](ui.md#compose-an-interface) only produces
  layout, actions and drawing. `retroflux-window::run_ui` hosts a custom
  desktop window with raw input and optional timed polling. Neither is a
  dependency of `retroflux-player`. You can replace either independently.
