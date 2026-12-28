# Retroflux on Android

The ARM64 app runs software-rendered libretro cores packaged in the APK.
The default build includes [Pulse](../cores/pulse/src/lib.rs), a diagnostic
machine that needs no game or firmware. The app uses the same
[Rust application and menus](architecture.md#graphical-application) as desktop.
It needs no network access or shared storage permissions.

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
host and Pulse libraries in `target/android/retroflux.apk`. It signs with a
**local test key**, not a distribution key. Keep the generated `retroflux/android-debug.p12`
in your XDG data directory (default `~/.local/share`) to install updates
without removing the app and its preferences. The debug password is public;
protect the file itself and never use this key to sign releases.

Enable USB debugging and authorize this computer on **one** USB device.
`mise run android:run` builds, installs with `adb -d install -r` and launches
`org.retroflux.handheld`. You can also open **Retroflux** from the app drawer.

## Package additional cores

Pass each trusted **Android ARM64** shared object explicitly to the build.
For example, to play Game Boy and Game Boy Color games, use an extracted
[Android core package](core-packaging.md) or its Cargo build output:

```sh
mise run android:build -- /path/to/retroflux_gb_libretro_android.so
adb -d install -r target/android/retroflux.apk
```

The script also accepts `libretroflux_gb_libretro.so`. Both names install as
`lib/arm64-v8a/libretroflux_gb_libretro.so` in the APK. Supply all desired
cores on **every** build. `mise run android:run` rebuilds with Pulse only;
after a custom build, install as above and launch from the app drawer.

Only cores in the frontend's bundled system/extension mapping can run. The
browser can list a game even if the corresponding core wasn't packaged;
opening it reports the missing library. Copying a library into `ROMs/` won't
install it. The app loads cores only alongside the installer-extracted host.
Cores run native code with the app's privileges. Trust their dependencies
and verify they support repeated initialization on successive playback
threads and coexistence with other loaded cores. Review each core's license,
notices and corresponding source requirements before distributing an APK.

## Upgrade from a loose-file library

Back up your games and saves first. Update in place with the same signing
key; **don't uninstall or clear app data**. [Include the separate cores](#package-additional-cores)
your games need in the new APK. Loose games in the old `files/Library/` or
under `files/ROMs/` aren't listed. Retroflux leaves them in place and shows
a reminder for recognized files. Tap **Back** to continue.

Quit the app. Under `/sdcard/Android/data/org.retroflux.handheld/files/`,
copy each game into its system folder: for example, `Library/Game.gb` goes
to `ROMs/gb/Game.gb` and `Library/Pulse.pulse` to `ROMs/pulse/Pulse.pulse`.
Keep both copies if a name is taken (the app seeds its own Pulse demo).
Restart and verify the games. The [example below](#add-a-game) also works
with original copies on your computer.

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

Use `ROMs/gbc/` for Game Boy Color. With the corresponding cores packaged,
use `ROMs/gba/`, `ROMs/nes/` and `ROMs/snes/` (`.sfc` or `.smc`). The demo lives
in `ROMs/pulse/`. Loose files directly under `ROMs/` are ignored.
Put optional [ES-DE data](library.md#library-layout) in `files/ES-DE/` and
trusted [themes](emulationstation-themes.md#using-a-theme) in `files/Theme/`
(default) or `files/Themes/<name>/`, beside `files/ROMs/`.
If the external directory is unavailable, the app opens its internal Pulse
library instead. Restore external storage and restart to see your games.

Use `.gb` or `.gbc` files for Game Boy, optionally [compressed](architecture.md#content)
as ZIP, 7z or `.gb.zst`. No Game Boy game is included. The app gives cores internal system and save directories. Where
supported, the frontend checkpoints battery RAM and RTC on pause and saves
them at clean exit. The pause menu has ten manual state slots. **Play** can
[resume the last clean exit](library.md#launch-games); **Start Fresh** skips
the resume state but keeps battery saves.
Uninstalling deletes the app's library, saves and settings; keep your
originals elsewhere.

## Try it

- In Clean, switch systems with left/right or tap a tab. Choose a game with
  up/down and A, or tap its row. Y opens Game Actions. Start opens App Settings
  for UI size and theme selection. B goes back in the library. [Navigation sounds](emulationstation-themes.md#motion-and-sound)
  stop when the app loses focus or starts a game.
- Use the D-pad, A, B, Start and Select in Game Boy games. In Pulse, hold B
  to reverse the moving bar. To pause, tap the screen, press
  Android Back or click both sticks together. The [game menu](ui.md#in-game-options)
  overlays the frozen frame. Use **Reset**, **Resume** or **Quit Game**. Android Back
  goes up one level. Touch controls are for menus, not a virtual gamepad.
- Press Home and reopen the app. The player pauses on focus loss, closes
  audio and releases the GPU surface when Android removes the window. It
  resumes the same session if the activity survived. Android can kill the process
  without a clean exit. A pause checkpoint isn't a new resume state, and
  progress since the last successful save may be lost.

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
