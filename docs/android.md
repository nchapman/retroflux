# Retroflux on Android

The ARM64 app runs software-rendered libretro cores packaged in the APK.
The build includes Retroflux's own emulators, a set of
[others](#bundled-emulators) and [Pulse](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse/src/lib.rs), a diagnostic
machine that needs no game or firmware. The app uses the same
[Rust application and menus](architecture.md#graphical-application) as desktop.
It works offline. The Internet permission lets the launcher
[fetch missing game information and artwork](library.md#automatic-game-information)
from Retroflux DB for the whole library as you browse. It asks for file access when you
[set up your Retroflux folder](#set-up-your-retroflux-folder).

## Build and install

Use Linux or macOS with Rust, mise and an ARM64 Android device (API 26 or
newer) with a compatible GPU. The tasks use the mise Android SDK and Temurin
11. In that SDK, install platform-tools, build-tools 30.0.3, platform android-31
and NDK 26.1.10909125. `ANDROID_NDK_HOME` can override the NDK location. Set
`ANDROID_PLATFORM=android-35` to link resources against an installed API 35
platform instead of API 31.

```sh
rustup target add aarch64-linux-android
mise run android:check
mise run android:build
```

The [build script](../apps/retroflux-android/build.sh) packages the optimized
host, Pulse and the bundled emulators in `target/android/retroflux.apk`. It signs with a
**local test key**, not a distribution key. Keep the generated `retroflux/android-debug.p12`
in your XDG data directory (default `~/.local/share`) to install updates
without removing the app and its preferences. The debug password is public;
protect the file itself and never use this key to sign releases.

Enable USB debugging and authorize this computer on **one** USB device.
`mise run android:run` builds, installs with `adb -d install -r` and launches
`org.retroflux.handheld`. You can also open **Retroflux** from the app drawer.

## Bundled emulators

Android and macOS [fetch](../tools/fetch-bundled-cores.sh) the same
[pinned emulators](releases.md#app-emulator-pins) using Python 3.8+ and curl. You need a
network connection unless all the ZIPs are cached. The build stops if any
checksum differs. Retroflux's own emulators come first, then
[ES-DE's order](library.md) decides among
[the other defaults](releases.md#emulator-catalog). A core with an Android
download in the catalog isn't necessarily included or runnable in the app.

To try your own build of one, pass its **Android ARM64** shared object. It replaces
the bundled one with the same name:

```sh
mise run android:build -- /path/to/libretroflux_gb_libretro.so
adb -d install -r target/android/retroflux.apk
```

The script also accepts names like `retroflux_gb_libretro_android.so`. Supply it on
**every** build: `mise run android:run` rebuilds with the bundled ones only.

The build warns about cores linked for 4 KB memory pages, which may not load on
devices with 16 KB pages. The [pinned releases](releases.md#emulator-cores)
now target 16 KB pages, but older builds and local overrides may not.
To refuse those builds, use `mise run android:build -- --require-16k` followed
by any replacement cores. This checks every staged ARM64 library, including
the host and Pulse, before signing. It checks ELF alignment, not playback
on a 16 KB device.

Only emulators in the frontend's list can run. Copying a library into `ROMs/` won't
install it. The app loads cores only alongside the installer-extracted host.
Cores run native code with the app's privileges. Trust their dependencies
and verify they support repeated initialization on successive playback
threads and coexistence with other loaded cores. Review each core's license,
notices and corresponding source requirements before distributing an APK.

## Set up your Retroflux folder

On first launch, choose or create one folder for everything, on an SD card or in
internal storage. Retroflux fills it in. [Setup](library.md#set-up-your-retroflux-folder)
is the same as on desktop. Two system screens appear on Android:

- **File access.** Emulators open games and write saves with ordinary paths.
  Android 11 and newer call this **All files access**; older versions show a
  storage permission. If you turn it off later, the app asks again.
- **The folder picker.** Choose a folder in internal storage or on an SD card.
  Android 11 and newer don't allow the top of internal storage or `Download`
  itself; choose or create a folder inside. Cloud folders have no path and
  are refused.

To use another folder, press Start and open **General** → **Retroflux Folder**.

## Add a game

Copy games into your folder with a file manager, over USB or with `adb`.
For example, with `Retroflux` at the top of internal storage, add a cartridge you
have permission to use, such as Tangram Games' [Tobu Tobu Girl](https://tangramgames.itch.io/tobutobugirl):

```sh
adb -d push "Tobu Tobu Girl.gb" /sdcard/Retroflux/ROMs/gb/
adb -d shell am start -S -W -n org.retroflux.handheld/.MainActivity
```

Quit any running game first: this restarts the app. Use `ROMs/gbc/` for Game
Boy Color. Use `ROMs/gba/`, `ROMs/nes/`
and `ROMs/snes/` (`.sfc` or `.smc`). Put optional [ES-DE data](library.md#library-layout)
in `ES-DE/` and trusted [themes](emulationstation-themes.md#using-a-theme) in
`Theme/` or `Themes/<name>/`, beside `ROMs/`.

Use `.gb` or `.gbc` files for Game Boy, optionally [compressed](architecture.md#content)
as ZIP, 7z or `.gb.zst`. No Game Boy game is included. To check an app
without a game, copy any one-byte file to `ROMs/pulse/Demo.pulse`. Cores use the library's `BIOS/`, and
[saves](library.md#find-and-move-saves) go in `Saves/` and `States/`. Where
supported, the frontend checkpoints battery RAM and RTC on pause and saves
them at clean exit. The pause menu has ten manual state slots. **Play** can
[resume the last clean exit](library.md#launch-games); **Start Fresh** skips
the resume state but keeps battery saves.
A folder that Retroflux creates contains `.nomedia`, so its box art stays out of
the gallery.
Uninstalling deletes the app's settings, but not your Retroflux folder. Shared
storage has no file locks, so don't let another app write the same saves
while a game is running.

## Try it

- In Clean, use up/down and A to open a system, then choose a game the
  same way. You can also tap either row. Y opens Game Actions. Start opens App Settings
  for UI size and theme selection. B goes back in the library. [Navigation sounds](emulationstation-themes.md#motion-and-sound)
  stop when the app loses focus or starts a game.
- Use the D-pad, A, B, Start and Select in Game Boy games. To pause, tap the screen, press
  Android Back or click both sticks together. The [game menu](ui.md#in-game-options)
  overlays the frozen frame. Use **Reset**, **Resume** or **Quit Game**. Android Back
  goes up one level. Touch controls are for menus, not a virtual gamepad.
- Press Home and reopen the app. The player pauses on focus loss, closes
  audio and releases the GPU surface when Android removes the window. It
  resumes the same session if the activity survived. Folding, docking, resizing or
  changing the system language doesn't restart it. Android can kill the process
  without a clean exit. A pause checkpoint isn't a new resume state, and
  progress since the last successful save may be lost.

To try a fixed [UI base](ui.md) instead of automatic sizing, pass
`RETROFLUX_UI_BASE` as a string extra on a fresh launch. For example,
with **no game running** (`-S` stops the existing process):

```sh
adb -d shell am start -S -W -n org.retroflux.handheld/.MainActivity --es RETROFLUX_UI_BASE 110
```

The player's saved UI Size still applies on top. Resuming the activity
keeps its base. Start again without the extra to restore automatic sizing.

## Check launcher re-entry

With no game running, start the installed app by component to exercise a
launch intent different from the one the home screen sends:

```sh
adb -d shell am start -S -W -n org.retroflux.handheld/.MainActivity
```

Start a game, open its pause menu, press Home, then tap the Retroflux icon
(not Recents). With the process still alive, expect the same pause menu,
not a second library. Check that only one Retroflux activity is in the stack:

```sh
adb -d shell dumpsys activity activities | awk '
    /Hist +#[0-9]+:.*org\.retroflux\.handheld\/\.MainActivity/ { count++; print }
    END { exit count != 1 }'
```

## Check performance

Run a game for at least 30 seconds, then pause. With `adb` on your path:

```sh
adb -d logcat -d --pid="$(adb -d shell pidof org.retroflux.handheld)" -s RustStdoutStderr
adb -d shell dumpsys meminfo org.retroflux.handheld
```

Compare the logged rate with the core's target (59.728 Hz for Game Boy). Check stalls and
48 kHz audio underruns. Core steps are not display presents. To check actual
presentation timing, use `dumpsys SurfaceFlinger --list` on the device and
`dumpsys SurfaceFlinger --latency` with the current activity layer name while
the game is running. Compare total PSS and Graphics during playback and after
Home.
