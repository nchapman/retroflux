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

## Sideload and update

When a [stable release](https://github.com/nchapman/retroflux/releases)
includes an APK, use an ARM64 device running Android 8.0 or later. Choose
one of these paths:

- **[Obtainium](https://github.com/ImranR98/Obtainium):** choose **Add App**,
  enter `https://github.com/nchapman/retroflux` and use the GitHub source.
  Leave prereleases off. Install the ARM64 APK and let Obtainium check for
  future releases. Android may ask you to confirm updates.
- **Manual:** download `Retroflux-X.Y.Z-arm64-v8a.apk` from the release,
  not a core ZIP. Compare its SHA-256 with the adjacent `.apk.sha256` file.
  Open the APK, allow installation from the app you used if prompted, and
  follow [folder setup](#set-up-your-retroflux-folder). To update, open the
  newer APK and choose **Update**. Don't uninstall first.

Both methods use the same app ID and release signing certificate. If Android
rejects an update, check the signer and version before removing anything.
Local development builds use a different key and **cannot** update in place
to a public build. Back up your Retroflux folder and settings before switching;
uninstalling deletes private app data.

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

## Prepare a release APK

The [Release workflow](releases.md#publishing-binaries) builds the ARM64
APK from the same source archive as the desktop apps. It runs Cargo offline
but still needs the [pinned emulator downloads](releases.md#app-emulator-pins).
For DB snapshots the runner downloads only the locked Android libraries.

- **Rehearsal:** run Release on `main` with an existing tag and **publish**
  off. The Linux runner builds and checks an unsigned APK without the key.
- **Publication:** stable tag pushes or an explicit **publish** run on
  `main` sign on a fresh runner after all builds succeed. The tag must be
  part of `main`; only `main` supplies the signing and publishing tools.
  The signing step
  uses repository Actions secrets `ANDROID_KEYSTORE_BASE64` (single-line
  base64 PKCS12), `ANDROID_KEYSTORE_PASSWORD` (also the key password),
  `ANDROID_KEY_ALIAS` and `RETROFLUX_CERT_SHA256`. It verifies the previous
  stable APK, if any, and the new one against the same fingerprint. Only the
  signed APK and its checksum join the release assets. The temporary keystore
  is removed on exit. The historical v0.1.0 and v0.2.0 releases stay desktop-only.

### Local signing and device testing

For a **local** build without publishing, use the prerequisites above with
Build Tools 36.0.0 (including `zipalign -P 16`), a trusted checkout of the
intended release revision and its reviewed pins. Run `mise run check` and
`mise run android:check` first.

1. Use the same dedicated long-lived Android signing key as CI, stored
   outside the checkout. Keep secure offline backups of the keystore and
   password. Record its certificate SHA-256 independently, for example from
   `keytool -list -v -keystore /secure/retroflux.p12 -alias retroflux`.
   Keep that fingerprint fixed for subsequent releases.
2. Use the intended stable GitHub tag. For example, for a first APK:

   ```sh
   mise run android:release -- v0.3.0 --first \
     --keystore /secure/retroflux.p12 --alias retroflux \
     --certificate "$RETROFLUX_CERT_SHA256"
   ```

   Enter the password at the signer prompt. On later releases replace
   `--first` with `--previous /path/to/last-published.apk`. The tool verifies
   the old and new signatures, package, ABI and versions. Tag `vX.Y.Z` sets
   versionName `X.Y.Z` and versionCode `X × 1000000 + Y × 1000 + Z`; each
   component is 0–999. The code must increase. No local core overrides or
   fallback to the development key are allowed. Release builds require
   16 KB ELF alignment for every bundled library.
3. Inspect the APK and checksum under `target/android/releases/<tag>/`.
   Test a fresh install and an update over the previous release on hardware;
   check that the library, preferences and saves survive. Verify the
   [notices and corresponding sources](releases.md#emulator-catalog)
   against what shipped, including third-party components.
4. After approval, publish with Release rather than uploading a second APK.
   Include the signing certificate fingerprint and corresponding source
   downloads in the tag notes. Never move a tag or
   replace a published APK. Confirm discovery and upgrade in Obtainium.
   Its [GitHub source at 6d104b8](https://github.com/ImranR98/Obtainium/blob/6d104b8a485e03a9c6d9ef8b6986f55b5291cc2e/lib/app_sources/github.dart#L685-L750)
   filters release assets and reads the tag by default.

## Bundled emulators

Android and macOS [fetch](../tools/fetch-bundled-cores.sh) their respective
[pinned emulators](releases.md#app-emulator-pins) using Python 3.8+, curl and
`zstd`. You need a network connection unless all the downloads are cached. The build stops if any
checksum differs. Retroflux's own emulators come first, then
[ES-DE's order](library.md) decides among
[the other defaults](releases.md#emulator-catalog). A core with an Android
download in the catalog isn't necessarily included or runnable in the app.

The default bundle covers the **29 system folders** in the curated card
selections, including the planned PS2 folder. The larger cards use these
additional cores:

| System | Bundled core | Card format |
| --- | --- | --- |
| Nintendo 64 | ParaLLEl N64 | `.z64.zst` |
| Nintendo DS | melonDS DS | `.nds.zst` |
| Dreamcast | Retroflux DC (technical preview) | CHD only |
| PSP | PPSSPP | CHD |
| Saturn | Beetle Saturn | CHD, M3U |
| 3DO | Opera | CHD |
| GameCube | Dolphin | RVZ, M3U |
| PlayStation 2 | PCEE2 (`pcee2`), ParaLLEl PS2 (`pcsx2`) | CHD |

**PS2:** Automatic selection prefers PCEE2 for CHD and ISO. Use **Game Actions →
Emulator** to keep ParaLLEl PS2 for an existing game or system. Back up your
saves before switching; save states aren't interchangeable.

**Original Xbox (experimental):** The APK also includes [xemu](https://github.com/WizzardSK/xemu-libretro).
It needs Android 10+ and a compatible Vulkan device. The pinned
[SDK supplies the Vulkan context](https://github.com/nchapman/retroflux-sdk/blob/a49c4f65f3e519b094e5c8b9a7393d99d2891b99/docs/sdk-video.md#android-vulkan).
The Pulse diagnostic verified frame delivery on Android, not Xbox game
compatibility. See [Xbox setup](library.md#launch-games) for disc formats
and required firmware.

**Multi-disc games:** [Retroflux PSX v0.3.0](https://github.com/nchapman/retroflux-psx/blob/fb4edc2d09ec0704cb22eaa5b7e0b29720a122aa/src/lib.rs#L422-L425)
opens M3U playlists on macOS and Linux. Android uses **Beetle PSX** for
playlists and Retroflux PSX for individual CHDs. Keep the playlist and its
discs together. [Retroflux DC v0.1.0](https://github.com/nchapman/retroflux-dc/blob/664e681efe19de7c12a6b08b2f0b98d8b4c4f6b6/src/frontend.rs#L258)
opens standalone CHDs, not the five Dreamcast playlists on the cards.

Leave the arcade ZIPs intact under
`fbneo/` so they use FinalBurn Neo rather than the generic arcade default.

**Bundled doesn't mean playable on every device.** The Android loader
supports Vulkan, not OpenGL or GLES. GameCube playback with
[Dolphin](../crates/retroflux-frontend/licenses/dolphin.txt) remains unverified.
[Retroflux DC can open its own GPU device](https://github.com/nchapman/retroflux-dc/blob/664e681efe19de7c12a6b08b2f0b98d8b4c4f6b6/src/frontend.rs#L143-L152)
and return pixels. It still requires a compatible Vulkan driver on Android.
ParaLLEl N64 still defaults to Angrylion on Android. Rendering
speed and controls, including DS touch input, still need device testing.

Supply firmware and core data separately in [`BIOS/`](library.md#launch-games).
For example, use `sega_101.bin` (Japan) or `mpr-17933.bin` (US/Europe) for
Saturn, `pcsx2/bios/` for PS2, `PPSSPP/` for PSP assets and `dolphin-emu/Sys/`
for Dolphin data. These packages don't include your games or system dumps.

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
