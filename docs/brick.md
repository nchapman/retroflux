# Retroflux on TrimUI Brick

The experimental Brick host runs as a [LessUI](https://github.com/LessUI-hq/LessUI)
**Tool** or [directly on Linux](#launch-directly-on-the-brick). It shares
[the same Rust application](architecture.md#graphical-application) with desktop
and Android. It uses SDL2, a 1024×768 OpenGL ES 2 window, ALSA through CPAL,
and the same compiled-in Pulse and Game Boy / Game Boy Color cores as
[Android](android.md). An [optional Libretro mode](#trusted-libretro-core)
adds GLES 2 hardware rendering. The stock launcher enables only built-in cores.
**Local and QEMU tests do not establish compatibility with a physical Brick.**

## Try the handheld build on Linux

Install mise, Mesa, and the SDL2 and ALSA development packages. Use a graphical
session with room for a 1024×768 window. On Debian or Ubuntu, the development
packages are `libsdl2-dev`, `libasound2-dev` and `pkg-config`.

```sh
mise run brick:run
mise run brick:test
LIBGL_ALWAYS_SOFTWARE=1 mise run brick:test
```

`brick:run` uses the actual [SDL host](../apps/retroflux-brick/src/host.rs),
not a desktop skin. It creates `target/brick/sd/Roms/Pulse.pulse` if absent.
Add your own uncompressed `.gb` or `.gbc` files under that `Roms` directory.
Use a **test copy**: the simulated card, saves and preferences are all under
`target/` and can disappear during cleanup. No touch or mouse input is needed.

| Action | Brick | Local keyboard |
| --- | --- | --- |
| Move / page | D-pad | Arrows |
| Confirm / back | A / B | Z / X |
| X / Y (favorite in library) | X / Y | A / S |
| Shoulders | L / R | Q / W |
| Start (library size) / Select | Start / Select | Enter / Backspace |
| Pause, go back, exit at library root | Tap Menu | Escape or F1 |
| Close the local host | — | F10 |

Choose **Quit Game** to return to the library. In the [pause menu](ui.md#in-game-options),
Left/Right selects a state slot on the save/load rows. Battery RAM and RTC are
separate from manual snapshots. The host pauses on SDL focus loss and clears
held inputs. It doesn't implement hardware suspend or change CPU, speaker or
backlight settings. Menu + volume is reserved for LessUI brightness control.

Both tasks set `MESA_GLES_VERSION_OVERRIDE=2.0`. Check the reported GL version
and renderer; a non-Mesa driver may ignore the override. `brick:test` compares a
shared menu against a non-sRGB wgpu RGBA8 target (one 8-bit level of blend
rounding allowed), checks
video orientation, scanlines and notifications, then runs 180 Pulse publications
with a temporary library, pause, save preview and load. It opens the default
audio device and may play a quiet tone. Check the audio counters: muted fallback
is not proof of audio output. The optional `parity` test needs a wgpu adapter;
the normal `handheld` build has no wgpu or winit dependency. The Brick blends
in display-encoded space, so translucent pixels and text edges can differ from
a desktop surface that uses linear blending with sRGB conversion.

### Time a game launch

Run `RETROFLUX_LAUNCH_LOG=1 mise run brick:run` or set the same variable in
the device launcher. Lines starting with `Launch` on stderr share one monotonic
clock in milliseconds across threads and launches. Subtract **library confirm**
from **first swap returned** for the time from selection through the first
buffer swap, not the panel's scanout time. Compare adjacent milestones to
isolate loading, audio open, frame production and rendering. Audio also opens
on resume. Capture stderr in RAM on the handheld to avoid timing SD writes.

### Isolate audio startup

`mise run brick:audio` uses the [cross-build prerequisites](#build-the-aarch64-pak)
to build only the [silent comparison](../crates/retroflux-audio/examples/brick-audio.rs).
Copy `target/brick/brick-audio` to a temporary directory on the Brick and run
`./brick-audio` over SSH. It uses the default audio output without starting the
frontend, touching game data or changing the mixer. No button presses required.

On Linux, Retroflux tries 48 kHz stereo float on the default ALSA output
before asking CPAL to enumerate configurations. If the stream fails to open
or start, it falls back to normal negotiation. Explicit device selections and
other audio backends always use the device's default configuration.

The test opens 48 kHz stereo float streams directly and via CPAL's default
configuration lookup, checking that the two configurations match. Each run
waits for a silent callback. Compare **select** and **total** (through play)
with the separate Retroflux open and capability enumeration timings. Run it
under the same launcher conditions when comparing results: a menu holding
the audio device open can affect timings.

## Launch directly on the Brick

A Linux launcher can start `retroflux-brick --device` fullscreen without
LessUI. Set `RETROFLUX_DEVICE=brick` and `RETROFLUX_STORAGE` to the absolute
path of the mounted card root, not the `Roms` directory. Like `--lessui`,
this mode requires a controller and an existing library. It never adds Pulse.
Paths relative to the card root are:

- `Roms/` — game library.
- `Saves/Retroflux/` — battery saves, states and session settings.
- `.userdata/tg5040/Retroflux/` — history, favorites and UI size.

Only `--device` reads `RETROFLUX_READY`. If the launcher needs a readiness
signal, it can supply an absolute file path in a private temporary directory.
The host writes `ready\n` once after the first successful buffer swap returns,
not when the window opens. Invalid paths and write failures are reported on
stderr without ending the session. Otherwise leave the variable unset.

## Trusted Libretro core

The packaged launcher **doesn't load external cores by default**. To opt in,
specify one trusted shared library outside `Roms` and a comma-separated list
of content extensions, without dots. For example, with your own compatible
AArch64 Linux GLES 2 build of Flycast, edit the last line of **your local
copy** of `launch.sh` (the working directory is the pak):

```sh
exec ./retroflux-brick --lessui --trusted-core ./flycast_libretro.so chd,gdi
```

For a local build, append the same arguments after `--local target/brick/sd`
using a library built for the development host. Only select extensions the
core advertises. Pulse, GB and GBC stay on their built-in cores. The browser
never selects an executable from a ROM name, system tag or directory scan.

**This executes native code without a sandbox.** Trust the path, library,
dependencies and content. The library must follow the Libretro ABI, support
repeated initialization on successive worker threads and stop all activity
at deinit. Keep files in place until exit. No external core, firmware or game
is bundled. The example is not a claim that a particular Flycast build works
on the Brick. Test first with disposable data.

- Under the Retroflux saves directory (`$SAVES_PATH/Retroflux` on LessUI),
  system files use `Libretro/system` and core-managed saves use
  `Libretro/save`. These are separate from LessUI's
  emulator directories. There is no frontend Save RAM/RTC persistence for
  external cores yet. Don't assume progress will survive exit.
- The shared playback loop supports one pad, audio, pause, reset and quit.
  External cores use their default options. Manual states, settings, disc
  changes and user fast-forward aren't supported in this mode.
- Hardware cores must request GLES 2, not desktop GL, GLES 3 or Vulkan.
  The driver must support EGL 1.4, a shared pbuffer context and, for combined
  depth/stencil requests, `GL_OES_packed_depth_stencil` on ES 2. The worker
  copies the active framebuffer rectangle to a shared texture on the GPU.
  Both contexts wait for GPU completion before handing off or recycling the
  texture. There is no CPU readback fallback for GLES hardware frames.
- `mise run brick:test` builds the repository's diagnostic core. It checks
  GLES negotiation, callback resolution, depth/stencil, controller setup,
  orientation, repeated frames, the pause overlay, teardown and relaunch.
  Only tests read back the window to verify pixels. Neither those checks nor
  QEMU measure PowerVR performance or establish Dreamcast compatibility.

## Build the AArch64 pak

On x86-64 Linux use Docker, rustup, `pkg-config` and, for smoke, `qemu-aarch64`
(e.g. `qemu-user`). From this checkout:

```sh
mise exec -- rustup target add aarch64-unknown-linux-gnu
mise run brick:check
mise run brick:build
mise run brick:smoke
mise run brick:package
```

The [build script](../tools/brick-build.sh) extracts a digest-pinned LessUI
`union-tg5040-toolchain` image into `target/brick/` (about 2 GiB for the SDK).
It doesn't run the container or require a LessUI checkout. Rust's bundled LLD
handles modern object metadata; the SDK supplies GCC, startup files, sysroot,
SDL2 and ALSA. The stripped executable is `target/brick/retroflux-brick`.

`brick:smoke` runs that executable on a QEMU Cortex-A53 against the SDK loader
and libraries, without graphics or a sound device. An ALSA warning is expected.
It checks SDL event delivery, library launch, nonblank Pulse frames and a state
round trip in temporary storage. It does **not** emulate the display, drivers,
physical buttons, SD filesystem or device timing.

These are private builds. The binary links the pinned
[GPL-2.0-only Retroflux GB](https://github.com/nchapman/retroflux-gb/blob/22183bd6cbc928ba6d6f135fee3adbd8fea24615/LICENSE)
and embeds [Inter Tight](../crates/retroflux-ui/fonts/OFL.txt). Review licensing,
notices and corresponding source obligations before distribution.

If the staging pak contains extra files (including a locally added core),
`brick:package` refuses to update it. Move the existing pak aside and rerun
`brick:package` to create a clean copy. Keep customized launchers outside the
staging directory; packaging replaces `launch.sh` and `retroflux-brick`.

## Build for the Anbernic RG40XX V

Use the same SDK prerequisites as above, plus Bubblewrap, QEMU, `timeout`
and `readelf`. From a
trusted stock RG40XX V image (tested with the Ubuntu 22.04 runtime), copy
these **AArch64 files**, following symlinks, from `/usr/lib/aarch64-linux-gnu/`
into `target/rg40xxv/runtime/` under the names shown:

```text
ld-linux-aarch64.so.1  libasound.so.2  libc.so.6  libdl.so.2
libgcc_s.so.1          libm.so.6       libpthread.so.0
```

Run `mise run rg40xxv:build`. Use **only** `target/rg40xxv/retroflux` on
this device, with `--device`, `RETROFLUX_DEVICE=rg40xxv` and an absolute
`RETROFLUX_STORAGE` directory. Keep the runtime files local, out of Git and
off the card. The handheld already provides them.

The Brick SDK's ALSA library exports unversioned symbols. On the Anbernic,
those imports can bind to legacy ALSA functions with different calling
conventions, leaving channel counts unset. The RG build links against the
versioned `libasound.so.2` and verifies the channel query ABI. It then runs
`--smoke` in Bubblewrap with the target loader and runtime, SDK SDL2 and an
integer-only ALSA null output. This exercises format negotiation without
opening a real device. It cannot verify speaker routing or volume controls.

## First hardware check

1. Back up the SD card. Copy **only** `target/brick/Tools/tg5040/Retroflux.pak`
   to `Tools/tg5040/Retroflux.pak` on a LessUI card. It contains `launch.sh`
   and `retroflux-brick`. No firmware, SDK libraries, games or saves are bundled.
2. For a no-ROM test, copy the one-byte `Pulse.pulse` created by `brick:run`
   into `Roms/` on the card. The device build never seeds the library. Open
   **Tools → Retroflux** on a Brick (`LESSUI_DEVICE=brick`, not Smart Pro).
3. Confirm that the whole library is visible and upright. Check D-pad, face
   buttons, shoulders, triggers, Menu and Menu + volume. Play Pulse for at
   least a minute; check motion and audio, pause, change scale, save and load.
4. Try a known-good Game Boy cartridge. Quit, relaunch and check the preview,
   state and battery save. Tap Menu at the library root to return to LessUI.
   Check `$LOGS_PATH/Retroflux.log` for loader or driver errors, controller
   counts, frame rates and audio underruns. Verify sleep/wake separately on
   hardware; don't rely on it to preserve unsaved progress.
5. Remove the pak to uninstall. The library is `$SDCARD_PATH/Roms`; battery,
   states and session settings use `$SAVES_PATH/Retroflux`. History, favorites
   and UI size use `$USERDATA_PATH/Retroflux`. Keep those directories if you
   want to retain your data. Existing LessUI save files aren't imported.
