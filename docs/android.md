# Retroflux on Android

The ARM64 app runs the SDK's [Pulse](../cores/pulse/src/lib.rs) diagnostic
machine in the same library UI as desktop Retroflux. It installs its own
one-byte cartridge in app-private storage. No storage permission, network,
external cores or ROMs are needed. This version does not import games or
load Libretro libraries. The app is separate from the [core packages](releases.md).

## Build and install

Use Linux or macOS with Rust, mise and an ARM64 Android device (API 26 or
newer) with a compatible GPU. The tasks use the mise Android SDK and Temurin
11. In that SDK, install platform-tools, build-tools 30.0.3, platform android-31
and NDK 26.1.10909125. `ANDROID_NDK_HOME` can override the NDK location.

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

## Try it

- Use the D-pad and A to open Pulse, or tap its row. Y toggles a favorite;
  Start opens the UI size selector. B goes back in the library.
- During playback, hold B to reverse the moving bar. Tap the screen, press
  Android Back or click both sticks together to pause. Choose **Resume** or
  **Quit Game**. Touch controls are for menus, not a virtual gamepad.
- Press Home and reopen the app. The player pauses on focus loss, closes
  audio and releases the GPU surface when Android removes the window. It
  resumes the same session if the activity survived. Process death starts a
  fresh session; history, favorites and UI size persist.

## Check performance

Run Pulse for at least 30 seconds, then pause. With `adb` on your path:

```sh
adb -d logcat -d --pid="$(adb -d shell pidof org.retroflux.handheld)" -s RustStdoutStderr
adb -d shell dumpsys meminfo org.retroflux.handheld
```

Compare the logged core rate with Pulse's 60 Hz target and check stalls and
48 kHz audio underruns. Core steps are not display presents. To check actual
presentation timing, use `dumpsys SurfaceFlinger --list` on the device and
`dumpsys SurfaceFlinger --latency` with the current activity layer name while
Pulse is running. Compare total PSS and Graphics during playback and after
Home. These numbers characterize the frontend with Pulse, not heavier cores.
