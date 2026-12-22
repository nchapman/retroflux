# Retroflux on Android

The ARM64 app runs Game Boy and Game Boy Color cartridges with the native
[Retroflux GB](https://github.com/nchapman/retroflux-gb/tree/8d0c8e9b8e84694e9f8a1eed7d7105d99bd8b691)
core. It also includes the SDK's [Pulse](../cores/pulse/src/lib.rs) diagnostic
machine. Both use the same [Rust application and menus](architecture.md#graphical-application) as desktop. The app needs no boot
ROM, network access or shared storage permissions. It does not load native
code from the library or use the separate [Libretro packages](releases.md).

These instructions are for local builds. The APK links the pinned
[GPL-2.0-only core](https://github.com/nchapman/retroflux-gb/blob/8d0c8e9b8e84694e9f8a1eed7d7105d99bd8b691/LICENSE)
against this checkout's SDK. Do not distribute the combined APK as MIT-only;
review licensing, notices and corresponding source requirements first.

GB/GBC and Pulse are the default. To add GBA, NES and SNES, use
`mise run android:check -- nintendo` and `mise run android:build -- nintendo`
with the same SDK setup. Use uncompressed cartridges. See the
[native profiles](native-playback.md) for storage and validation limits.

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
Rust library in `target/android/retroflux.apk`. It signs with a **local test
key**, not a distribution key. Keep the generated `retroflux/android-debug.p12`
in your XDG data directory (default `~/.local/share`) to install updates
without removing the app and its preferences. The debug password is public;
protect the file itself and never use this key to sign releases.

Enable USB debugging and authorize this computer on **one** USB device.
`mise run android:run` builds, installs with `adb -d install -r` and launches
`org.retroflux.handheld`. You can also open **Retroflux** from the app drawer.

## Add a game

Launch the app once to create its library. Quit any running game before
restarting. With `adb` on your path, copy a cartridge you have permission to
use, such as Tangram Games' [Tobu Tobu Girl](https://tangramgames.itch.io/tobutobugirl):

```sh
base=/sdcard/Android/data/org.retroflux.handheld/files
adb -d shell mkdir -p "$base/ROMs/gb"
adb -d push "Tobu Tobu Girl.gb" "$base/ROMs/gb/"
adb -d shell am start -S -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \
    -n org.retroflux.handheld/android.app.NativeActivity
```

Use `ROMs/gbc/` for Game Boy Color. The `nintendo` build also accepts
`ROMs/gba/`, `ROMs/nes/` and `ROMs/snes/` (`.sfc` or `.smc`). The demo lives
in `ROMs/pulse/`. Loose files directly under `ROMs/` are ignored.
Put optional [ES-DE data](library.md#library-layout) in `files/ES-DE/` and
trusted [themes](emulationstation-themes.md#using-a-theme) in `files/Theme/`
(default) or `files/Themes/<name>/`, beside `files/ROMs/`.
If the external directory is unavailable, the app opens its internal Pulse
library instead. Restore external storage and restart to see your games.

For Game Boy, use uncompressed `.gb` or `.gbc` files up to 8 MiB. No Game Boy game is
included in the APK. The app saves battery RAM and cartridge clocks in
internal storage on pause and clean exit, keyed by cartridge contents.
These in-game saves are separate from the ten manual save-state slots.
Uninstalling deletes the app's library, saves and settings; keep your
originals elsewhere.

## Try it

- Use the D-pad and A to open a system, then a game, or tap its row. Y opens Game Actions;
  Start opens Appearance for UI size and theme selection. B goes back in the
  library. [Navigation sounds](emulationstation-themes.md#motion-and-sound)
  stop when the app loses focus or starts a game.
- Use the D-pad, A, B, Start and Select in Game Boy games. In Pulse, hold B
  to reverse the moving bar. To pause, tap the screen, press
  Android Back or click both sticks together. The [game menu](ui.md#in-game-options)
  overlays the frozen frame. Use **Save State**, **Load State**, **Options**,
  **Reset**, **Resume** or **Quit Game**. Android Back goes up one level.
  Touch controls are for menus, not a virtual gamepad.
- Press Home and reopen the app. The player pauses on focus loss, closes
  audio and releases the GPU surface when Android removes the window. It
  resumes the same session if the activity survived. Process death starts a
  fresh session; history, favorites, UI size, explicitly saved settings and
  manual states persist. Use **Load State** to resume a manual snapshot.

## Check launcher re-entry

With no game running, start the installed app by component to exercise a
launch intent different from the one the home screen sends:

```sh
adb -d shell am start -S -W -n org.retroflux.handheld/android.app.NativeActivity
```

Start Pulse, open its pause menu, press Home, then tap the Retroflux icon
(not Recents). With the process still alive, expect the same pause menu,
not a second library. Check that only one Retroflux activity is in the stack:

```sh
adb -d shell dumpsys activity activities | awk '
    /Hist #[0-9]+:.*org\.retroflux\.handheld\/android\.app\.NativeActivity/ { count++; print }
    END { exit count != 1 }'
```

## Check performance

Run a game for at least 30 seconds, then pause. With `adb` on your path:

```sh
adb -d logcat -d --pid="$(adb -d shell pidof org.retroflux.handheld)" -s RustStdoutStderr
adb -d shell dumpsys meminfo org.retroflux.handheld
```

Compare the logged rate with the core's target (59.728 Hz for Game Boy,
60 Hz for Pulse). Check stalls and
48 kHz audio underruns. Core steps are not display presents. To check actual
presentation timing, use `dumpsys SurfaceFlinger --list` on the device and
`dumpsys SurfaceFlinger --latency` with the current activity layer name while
the game is running. Compare total PSS and Graphics during playback and after
Home.
