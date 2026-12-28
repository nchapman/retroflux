# Retroflux on Android

The ARM64 app runs software-rendered libretro cores packaged in the APK.
The default build includes [Pulse](../cores/pulse/src/lib.rs), a diagnostic
machine that needs no game or firmware. The app uses the same
[Rust application and menus](architecture.md#graphical-application) as desktop.
It needs no network access. It asks for file access when you
[choose a library folder](#choose-a-library-folder).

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
library can list a game even if the corresponding core wasn't packaged;
opening it reports the missing library. Copying a library into `ROMs/` won't
install it. The app loads cores only alongside the installer-extracted host.
Cores run native code with the app's privileges. Trust their dependencies
and verify they support repeated initialization on successive playback
threads and coexistence with other loaded cores. Review each core's license,
notices and corresponding source requirements before distributing an APK.

## Choose a library folder

On first launch, choose the folder that holds your games or create
`Retroflux` in internal storage. [Setup](library.md#choose-a-folder-in-the-app)
is the same as on desktop. Two system screens appear on Android:

- **File access.** Emulators open games and write saves with ordinary paths.
  Android 11 and newer call this **All files access**; older versions show a
  storage permission. If you turn it off later, the app asks again.
- **The folder picker.** Choose a folder in internal storage or on an SD card.
  Android 11 and newer don't allow the top of internal storage or `Download`
  itself; choose or create a folder inside. Cloud folders have no path and
  are refused.

To choose another folder, press Start and open **General** → **Library Folder**.

Earlier builds kept games in `Android/data/org.retroflux.handheld/files/`.
Update in place with the same signing key; **don't uninstall or clear app
data**. If that folder has games, setup offers to keep using it. When you
choose a new folder, setup copies existing battery saves, states and system
files into its `Saves/` and `BIOS/`, without replacing files already there.
The originals stay where they were. Games aren't copied.
Loose games in the old `files/Library/` or directly under `ROMs/` aren't listed;
move each into its system folder, such as `ROMs/gb/`.

## Add a game

Copy games into your folder with a file manager, over USB or with `adb`.
For example, after choosing **Create Retroflux Folder**, add a cartridge you
have permission to use, such as Tangram Games' [Tobu Tobu Girl](https://tangramgames.itch.io/tobutobugirl):

```sh
adb -d push "Tobu Tobu Girl.gb" /sdcard/Retroflux/ROMs/gb/
adb -d shell am start -S -W -n org.retroflux.handheld/.MainActivity
```

Quit any running game first: this restarts the app. Use `ROMs/gbc/` for Game
Boy Color. With the corresponding cores packaged, use `ROMs/gba/`, `ROMs/nes/`
and `ROMs/snes/` (`.sfc` or `.smc`). Put optional [ES-DE data](library.md#library-layout)
in `ES-DE/` and trusted [themes](emulationstation-themes.md#using-a-theme) in
`Theme/` or `Themes/<name>/`, beside `ROMs/`.

Use `.gb` or `.gbc` files for Game Boy, optionally [compressed](architecture.md#content)
as ZIP, 7z or `.gb.zst`. No Game Boy game is included. Cores use the library's `BIOS/` and `Saves/`. Where
supported, the frontend checkpoints battery RAM and RTC on pause and saves
them at clean exit. The pause menu has ten manual state slots. **Play** can
[resume the last clean exit](library.md#launch-games); **Start Fresh** skips
the resume state but keeps battery saves.
Uninstalling deletes the app's settings, but not your library folder. Shared
storage has no file locks, so don't let another app write the same saves
while a game is running.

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
adb -d shell am start -S -W -n org.retroflux.handheld/.MainActivity
```

Start Pulse, open its pause menu, press Home, then tap the Retroflux icon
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

Compare the logged rate with the core's target (59.728 Hz for Game Boy,
60 Hz for Pulse). Check stalls and
48 kHz audio underruns. Core steps are not display presents. To check actual
presentation timing, use `dumpsys SurfaceFlinger --list` on the device and
`dumpsys SurfaceFlinger --latency` with the current activity layer name while
the game is running. Compare total PSS and Graphics during playback and after
Home.
