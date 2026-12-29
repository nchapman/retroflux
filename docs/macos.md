# Retroflux on macOS

`Retroflux.app` packages the desktop player with the same
[emulators as the Android app](android.md#bundled-emulators). It opens the same [library and menus](ui.md) as the command line.

## Build

On a Mac with Rust, mise and the Xcode Command Line Tools:

```sh
mise run macos:build
open target/macos/Retroflux.app
```

The [build script](../apps/retroflux/macos/build.sh) needs Apple silicon,
Python 3.8+ and curl. Fetching [pinned emulators](releases.md#app-emulator-pins)
needs a network connection unless the ZIPs are cached. The app also includes
[Pulse](../cores/pulse/src/lib.rs), a diagnostic machine. To start it, copy any
one-byte file to `ROMs/pulse/Demo.pulse` in your Retroflux folder.

To try your own build of an emulator, pass it on **every** build:

```sh
mise run macos:build -- /path/to/libretroflux_gb_libretro.dylib
```

It replaces the bundled one with the same name. Cores go in
`Contents/Frameworks/Cores/`; the app loads no others. They run native code
with your account's privileges. Review each core's license, notices and source
requirements before sharing the app.

The app has an **ad hoc signature** for local use. It isn't notarized, so
Gatekeeper blocks a downloaded copy.

## Use

On first launch, [set up your Retroflux folder](library.md#set-up-your-retroflux-folder),
such as `~/Retroflux`. The app keeps its settings and the chosen location in
`~/Library/Application Support/Retroflux/`. Games, saves and system files stay
in your folder. With no arguments, the bundled executable opens the library;
with arguments it is the ordinary [command-line tool](cli.md). Quitting with
Command-Q, from the Dock or by logging out saves the running game first.

## Update the icon

Edit [icon.svg](../apps/retroflux/macos/icon.svg), render it at each `iconutil`
size with transparency and convert the iconset to `AppIcon.icns`.
