# Retroflux on macOS

`Retroflux.app` includes both PCEE2 and ParaLLEl PS2. It shares the
[Android app's core lineup](android.md#bundled-emulators) except for xemu,
which has no macOS ARM64 nightly in the pinned collection. It opens the same [library and menus](ui.md) as the command line.

## Build

On a Mac with Rust, mise and the Xcode Command Line Tools:

```sh
mise run macos:build
open target/macos/Retroflux.app
```

The [build script](../apps/retroflux/macos/build.sh) needs Apple silicon,
Python 3.8+, curl and `zstd`. Fetching [pinned emulators](releases.md#app-emulator-pins)
needs a network connection unless the downloads are cached. The app also includes
[Pulse](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse/src/lib.rs), a diagnostic machine. To start it, copy any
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

## Vulkan in the app

The app includes [MoltenVK 1.4.2](https://github.com/KhronosGroup/MoltenVK/releases/tag/v1.4.2).
No Homebrew, Vulkan SDK, driver manifest or environment setting is required.
The packaging script checks the public-API
macOS archive against its pinned SHA-256 before extracting the dylib. Keep
`Contents/Resources/MoltenVK.txt` (Apache 2.0 and dependency notices) with it.
The build signs `Contents/Frameworks/libMoltenVK.dylib` before the enclosing app.

Like [RetroArch 1.22.2](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L2405-L2443),
Retroflux can resolve [Vulkan entry points directly](https://github.com/KhronosGroup/MoltenVK/blob/db66022459ffb663aa2b50f6b018bc2e124f5edf/MoltenVK/MoltenVK/Vulkan/vulkan.mm#L307-L332).
We open the [embedded dylib](https://github.com/KhronosGroup/MoltenVK/blob/db66022459ffb663aa2b50f6b018bc2e124f5edf/Docs/MoltenVK_Runtime_UserGuide.md#L135-L160)
by absolute path relative to the running executable. A present but damaged
library fails Vulkan initialization rather than silently using a different
installation. Hosts without a bundled copy, including standalone CLI and Lab
builds, keep the [installed runtime search](cli.md#video-output). Exported
cores use the Vulkan interface supplied by their host.

On an Apple silicon desktop, `mise run macos:check` downloads the same archive
and stages a temporary app layout without signing it. It runs Vulkan Pulse
headless and [windowed](hardware-bench.md#presentation-gate) with a cleared
environment, then checks rejection of a corrupt copy. This is not a clean-Mac
release test. Before distribution verify `codesign --verify --deep --strict`
on the final app and test it on a Mac without an installed runtime, including
windowed Vulkan playback with a trusted Vulkan core.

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
