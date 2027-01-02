# Retroflux releases

**[Download Retroflux v0.2.0](https://github.com/nchapman/retroflux/releases/tag/v0.2.0)**.
Choose the desktop ZIP for your CPU and operating system. Compare its SHA-256
with `SHA256SUMS` (`shasum -a 256 FILE`, `sha256sum FILE` or PowerShell
`Get-FileHash FILE`). Extract to a new directory and follow `INSTALL.md`.
Keep the v0.2.0 frontend, Lab and Pulse together. That ZIP needs
separate emulator downloads. For new builds, put trusted libretro libraries
and their `.info` files in `Cores/` beside the executable. New frontend ZIPs
place the [Pulse export](https://github.com/nchapman/retroflux-sdk/tree/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/cores/pulse-libretro) there too. For interactive
play, open `retroflux ui ROOT` with a [trusted library](library.md#launch-games).
`run` is headless only. The [combined layout](#offline-desktop-bundle) is not
a published download.

## Emulator cores

Choose a core for your system, then download the ZIP for your host. The
core names link to the instructions for **that release**. Features on
`main` may not be in the download yet. See [Run a core](../README.md#run-a-core)
for the Retroflux command line.

| Core | System | Libretro download | Requirements and notices |
| --- | --- | --- | --- |
| [GB](https://github.com/nchapman/retroflux-gb/blob/v0.3.0/README.md) | Game Boy and Game Boy Color | [v0.3.0](https://github.com/nchapman/retroflux-gb/releases/tag/v0.3.0) | GPL-2.0-only. Keep the Blipper attribution. |
| [GBA](https://github.com/nchapman/retroflux-gba/blob/v0.3.0/README.md) | Game Boy Advance | [v0.3.0](https://github.com/nchapman/retroflux-gba/releases/tag/v0.3.0) | GPL-2.0-only. Keep the Blip Buffer attribution. |
| [NES](https://github.com/nchapman/retroflux-nes/blob/v0.3.0/README.md) | Nintendo Entertainment System | [v0.3.0](https://github.com/nchapman/retroflux-nes/releases/tag/v0.3.0) | GPL-2.0-only. |
| [SNES](https://github.com/nchapman/retroflux-snes/blob/v0.3.0/README.md) | Super Nintendo | [v0.3.0](https://github.com/nchapman/retroflux-snes/releases/tag/v0.3.0) | GPL-2.0-only. |
| [MD](https://github.com/nchapman/retroflux-md/blob/v0.3.0/README.md) | Mega Drive / Genesis, Sega CD, Pico, Master System, Game Gear and SG-1000 (`retroflux_md`, still named `retroflux_genesis` in v0.3.0) | [v0.3.0](https://github.com/nchapman/retroflux-md/releases/tag/v0.3.0) | [Genesis Plus GX terms](https://github.com/nchapman/retroflux-md/blob/v0.3.0/LICENSE-Genesis-Plus-GX.txt). No sale or commercial use. Sega CD needs a matching regional BIOS. |
| [PSX](https://github.com/nchapman/retroflux-psx/blob/v0.3.0/README.md) | PlayStation | [v0.3.0](https://github.com/nchapman/retroflux-psx/releases/tag/v0.3.0) | [GPL-2.0-or-later](https://github.com/nchapman/retroflux-psx/blob/v0.3.0/NOTICE-Beetle). Supply your own compatible US BIOS. |
| [P8](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/README.md) | PICO-8 cartridge PNGs (`retroflux_p8`, formerly `retroflux_pico`) | [v0.2.0](https://github.com/nchapman/retroflux-p8/releases/tag/v0.2.0) | MIT. Uses a fallback font. See [FAKE-08 credits](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/NOTICE-FAKE-08) and [Retroflux notice](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/NOTICE-Retroflux). |
| [DC](https://github.com/nchapman/retroflux-dc/blob/v0.1.0/README.md) | Dreamcast (technical preview) | [v0.1.0](https://github.com/nchapman/retroflux-dc/releases/tag/v0.1.0) | GPL-2.0-only. Standalone CHD and compatible graphics driver required for games. |
| [NG](https://github.com/nchapman/retroflux-ng/blob/v0.1.0/README.md) | Neo Geo MVS (technical preview) | [v0.1.0](https://github.com/nchapman/retroflux-ng/releases/tag/v0.1.0) | [FBNeo](https://github.com/nchapman/retroflux-ng/blob/v0.1.0/LICENSE-FBNeo) and Genesis Plus GX terms. Noncommercial only. Supply a non-merged game ZIP and `neogeo.zip`. |

Both Android and macOS include DC for standalone Dreamcast CHDs.
NG remains a separate download.
Back up saves before upgrading. PSX v0.3.0 can't load v0.2.1 snapshots;
keep your memory cards. For older NES and MD states, check the linked
core instructions for audio settings before loading a game.

When redistributing MD or NG, include complete source for the modified work
and its components (subject to the system exception). Preserve the notices,
including Musashi, Z80 and Blip Buffer.

Keep each core's library, metadata and notices together. Android downloads
are ARM64 libretro libraries, **not APKs**. The default Android build uses
a local development key. The [release APK for Obtainium](android.md#prepare-a-release-apk)
is signed separately by the frontend release workflow. macOS packages
use ad hoc signing, not Developer ID or notarization.

For each product the matching `-source-vendored.tar.gz` contains the exact
tagged sources, locked dependencies, notices and `REBUILD.txt` for offline
builds. Provide this archive alongside redistributed core binaries. GitHub's
automatic source links omit dependencies. The [playtest notes](public-playtest.md)
describe scope and upgrade precautions.

The player and [Retroflux SDK](https://github.com/nchapman/retroflux-sdk)
are separate projects. Record the player revision, SDK pin, emulator release,
libretro API and snapshot version independently. Don't bump snapshot formats
for packaging changes. See [core releases](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/releases.md) for emulator
builds, conformance, licensing and offline rebuilds.

## Emulator catalog

[core-catalog.json](../tools/core-catalog.json) records core IDs, display names,
upstream license labels, repositories, app defaults and published targets. To
expand the per-target filenames into URLs, run these offline queries at the
repository root (Python 3.8+):

```sh
python3 -B tools/core_catalog.py mgba
python3 -B tools/core_catalog.py --target android-arm64
python3 -B tools/core_catalog.py --defaults
```

With no filters, the query includes entries without builds. A target filter returns only
downloads for that OS and CPU, so it omits Pulse, which both apps build
from the SDK. A `default` entry must cover both ARM64 apps unless an explicit
`app_targets` list restricts the nightly to a subset. For example, xemu
is pinned only for Android; PCEE2 and ParaLLEl PS2 are pinned for both.
Missing builds never silently reduce the selected set.
Availability elsewhere doesn't mean Retroflux can package or launch the core.
The catalog isn't a runtime plugin directory or permission to redistribute.
Check actual terms, notices and corresponding source for each build; a
repository link doesn't identify the exact source of a nightly.

**Changing the bundle:** Review the metadata and native code first. Set
`default` in the catalog, [refresh the pins](#app-emulator-pins) and review
both files together. The build refuses missing, extra or duplicate pins.
Managed hosts use the IDs in the compiled-in lock, plus Pulse and the two
historical release names, not every catalog ID. A new default also needs a
frontend mapping; `mise run check` tests this. System/extension matching and
ES-DE ordering are still frontend policy.

**Settings → General → Licenses & Credits** lists projects in the default
bundle. Select a project to read its notices offline. Scroll by line, page
with Left/Right or swipe, and use Back to return to the same row. Android
and desktop can open the source link; card-based handhelds display the URL.
Core dependencies have their own list. Local library overrides aren't detected.

When pins change, keep the project title and authors in the catalog up to
date. Run `python3 -B tools/core_notices.py`
to regenerate [release notices](../crates/retroflux-frontend/licenses/releases.json)
from the verified ZIPs. Review each [nightly notice](../crates/retroflux-frontend/licenses/)
against upstream source separately. For xemu, verify downstream rights to
the embedded [XboxGraphicalPatches](https://github.com/icup321/XboxGraphicalPatches/issues/16)
before redistribution. The reference commits there are **not**
verified build commits. Check file-specific restrictions, missing credits,
and corresponding source before publishing; these screens aren't a complete
inventory of every driver or frontend dependency.

**Snapshot and refresh:** The initial catalog covers every Emulator, Computer
and Virtual machine in [libretro-super at d2c3eae](https://github.com/libretro/libretro-super/tree/d2c3eae849ce39a6182dbe865ed08ba5fe2f1fbd/dist/info),
plus selected engines, fantasy consoles, legacy build IDs and Retroflux cores.
It isn't a registry of every private fork or standalone game. Preserve the
[metadata license](../tools/LICENSE-libretro-super). For new entries, match
the exact case-sensitive `*_libretro.info` stem to the build rules, recipes
or core's CI. Use the port's repository (not necessarily GitHub), or `null`
if unknown. Don't infer the URL from the ID.

- **Buildbot:** The 2027-01-01 snapshot uses each target's `buildbot` directory
  and `.index-extended`, not a cross product. To refresh, check each directory's
  listing for `<id><suffix>.zip`; record only matching targets. Record unusual
  published filenames in `archives` (see Azahar). Some legacy builds are years
  old. Linux `armv7` nightlies are specifically NEON hard-float. Like
  [RetroArch 64abd1eb](https://github.com/libretro/RetroArch/blob/64abd1eb007a9cf95311737dbd20ef3aa77438c6/core_updater_list.c),
  read the listing as date, CRC and filename. Neither the date nor CRC pins
  the download.
- **GitHub:** Check each repository's release assets for the listed `tag`
  and `targets`. Keep historical `asset_ids` for renamed releases. The catalog
  query uses these tags for standalone downloads. App updates use the release
  captured by Retroflux DB rather than checking GitHub's latest tag again.

## App emulator pins

The [Android](android.md#bundled-emulators) and [macOS](macos.md#build) builds
use [one lock](../tools/bundled-cores.lock). Pulse comes from the SDK.
Explicit local overrides are not pinned. Install Python 3.8+, curl and
`zstd` (on macOS, `brew install zstd`).

To update, run from the repository root:

```sh
python3 -B tools/bundled_cores.py preview
# After reviewing the proposed changes and confirming the ID independently:
python3 -B tools/bundled_cores.py update --snapshot "$APPROVED_SNAPSHOT"
git diff -- tools/bundled-cores.lock
python3 -B tools/core_notices.py
mise run release:check
```

The updater resolves [one global snapshot](https://db.retroflux.io/v1/cores/latest)
for both targets. Use `preview --snapshot YYYY-MM-DD` for a specific day.
Preview only prints proposed pins. Before updating, confirm the global ID
against a trusted collector log or independently check changed library
digests against upstream builds. Do not pipe a live ID straight into update.
The ID binds the target manifests and library hashes but isn't a signature.
Each manifest must match its summary and contain every downloadable app
default. The updater recomputes the global and target IDs and verifies
all selected downloads and decoded libraries before replacing the lock.
A failure can populate the cache, but can't advance the pins. No core runs.

The header records the global snapshot ID. Each row gives the target, core
ID, release tag or build date, compressed and installed SHA-256 digests,
compressed and installed byte counts, and original GitHub ZIP digest
(`-` for nightlies). Builds fetch only missing `/cores/<sha256>.zst` files
from `db.retroflux.io`. They never resolve `latest`. Each file is a single
library, not a tarball. Both sizes and hashes are checked even on cache hits
in `.retroflux/bundled-cores/`. Delete a damaged cache entry and retry;
don't repin to repair it. Restore a previous reviewed lock and its credits
together for rollback.

Only the notice generator needs the original release ZIPs. It verifies
the ZIP and the library inside it, including historical names such as
`retroflux_genesis`. DB installs that library as `retroflux_md`.
Review native code, credits, nightly source references and redistribution
obligations before shipping. Checksums don't establish trust or permission.

## Build scope

Desktop ZIP targets are Windows x86-64 (MSVC), Linux x86-64 and macOS ARM64.
Use matching `.dll`, `.so` or `.dylib` libraries respectively. See the
[desktop workflow](../.github/workflows/desktop-builds.yml) for preflight
checks. The workflow builds the player here, then Lab and Pulse in the
pinned SDK. Desktop source archives include that workspace in `sdk/`;
verify `sdk/REVISION` and use `REBUILD.txt` to rebuild both offline.
See the [SDK release guide](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/releases.md) for independent
core targets. Build targets are **not** compatibility claims.

## Offline desktop bundle

**Distribution is on hold pending license review.** Separate product releases
remain the default. For private testing use [playtest packaging](playtest-packaging.md).
The bundle recipe is local only: no downloads, publication or Actions upload.
Do not give approval until the exact products, dependencies, corresponding
source, notices and combined distribution have been reviewed. A separate
library boundary alone does not settle license compatibility.

Use trusted, independently verified `PRODUCT-VERSION-source-vendored.tar.gz`
files from the individual release recipes. Supply exactly `retroflux` (including
Pulse), `retroflux-gb`, `retroflux-gba`, `retroflux-nes`, `retroflux-snes` and
`retroflux-psx`. MD is a separate product only. In a trusted `pins.toml`,
repeat this table for each product, substituting the approved stable version,
full lowercase commit ID and SHA-256 of that exact archive:

```toml
[retroflux]
version = "0.2.0"
revision = "<40 lowercase hex digits>"
sha256 = "<64 lowercase hex digits>"
```

Use Python 3.12+, Rust 1.99.0 and the [desktop build prerequisites](playtest-packaging.md#prepare-the-inputs)
on each target host. Use a clean environment with the toolchain installed
beforehand. Builds execute trusted code; offline Cargo isn't a sandbox. After
approval only, with archives in `sources/` and an existing output directory:

```sh
python3 -B tools/release_bundle.py --pins pins.toml --sources sources \
  --output dist --license-review-approved
```

The tool verifies all pins before compilation, builds each product separately
with frozen dependencies and runs the individual release checks. It writes
`retroflux-VERSION-bundle-TARGET.zip` and a `.zip.sha256` checksum, without
overwriting either. Verify the ZIP, extract to a fresh directory and check
`SHA256SUMS` there. `BUILD.json` records the target and pins; `Sources/`
contains all six original vendored archives with rebuild instructions and
`notices/` separates product terms. Keep these with the binaries. `Cores/`
contains six separate libretro libraries and five emulator `.info` files. No
BIOS or games are supplied. PSX requires `scph5501.bin`; packaging checks its
ABI and metadata, not gameplay. Qualify the extracted bundle separately.

## Build v0.1.0 binary candidates

Use the [candidate builder](../tools/build_binaries.py) on one of the three
native desktop targets above. It builds the frontend, Lab, Pulse and all four
core exports from the **published v0.1.0 source archives**, not the current
working trees. It checks each archive against a pinned SHA-256 before
extracting it. This executes native code: use a trusted Rust 1.99.0 toolchain,
Cargo configuration, environment and private output location. Install the
[desktop build dependencies](../README.md#quick-start), Python 3.12+, curl,
Git and Clang with ARMv4T support for the GBA test cartridge. On Windows use
the MSVC toolchain and put LLVM's `clang` on `PATH`.

```sh
mise run build:candidates -- --output target/candidates
# Or with an existing directory containing all five named *-source.tar.gz assets:
python3 -B tools/build_binaries.py --sources downloads --output target/local
```

Use a new output directory for every run. `--sources` skips the archive
downloads, not Cargo dependency resolution. From the resulting platform
directory, verify `SHA256SUMS` and check `BUILD.json` for the five source
commits. The staged frontend and Lab run each staged library with an original
probe (no content for Pulse). Lab checks serialization, save RAM, reset and
reload; the frontend must complete 60 headless frames. On macOS the libraries
use `@rpath` IDs and ad hoc signatures, not Developer ID or notarization.

On Linux or macOS, install the Android NDK and run:

```sh
rustup target add aarch64-linux-android
mise run build:candidates -- --android-ndk "$ANDROID_NDK_HOME" --output target/with-android
```

This also produces `android-arm64/` with API 24 cores, no frontend. Checks
cover ELF headers, 16 KB page support and required exported functions. The `.info` files come
from the paired desktop libraries, not Android execution. Test on a real
ARM64 device before distribution.

The manual [binary workflow](../.github/workflows/binary-candidates.yml)
runs the same recipe on three hosted desktops, adding Android on Linux.
Windows and Linux also run [paired save and reload checks](../tools/desktop_smoke.py)
with headless Retroflux, pinned RetroArch 1.22.2 builds and the generated
probes. Ubuntu 24.04's archive has 1.18.0, so CI verifies and installs the
1.22.2 `.deb` from
[Libretro’s stable PPA](https://launchpad.net/~libretro/+archive/ubuntu/stable)
without adding the PPA. It runs the checks directly under Xvfb with PulseAudio.

**Linux AppImage issue:** The 1.22.2 AppImage crashed before the first
diagnostic frame on the [hosted runner](https://github.com/nchapman/retroflux/actions/runs/50535100064)
and a physical Intel laptop. It also crashed with Gambatte, mGBA, Nestopia and
Snes9x on the laptop. Arch’s signed 1.22.2-6 package saved and reloaded all four
third-party cores and all four Retroflux cores there. The fault is unresolved;
use a native package instead of that AppImage for these checks.

The Linux check first runs the [independent diagnostic](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/tests/test-core/src/lib.rs) without the SDK.
It must reach three frames, request shutdown, save a state and unload. A
failure here helps distinguish host issues from release-core regressions.
The four release probes must still complete without requesting shutdown.

RetroArch on Windows uses GDI with audio disabled. Only in that mode, the exact `[ERROR] failed_to_start_audio_driver`
message is logged but does not fail the state test. Other errors, shutdowns
and missing save or restore evidence still fail it. Review the logs for audio
drops and fallback drivers. Neither setup verifies physical controllers or speakers.

By default the workflow prints checksums and discards the binaries. To retain
candidates for packaging, supply a public [age](https://age-encryption.org/)
recipient as the `recipient` dispatch input. Keep the private identity outside
the checkout and never send it to Actions. The workflow uploads **encrypted**
candidate archives for three days, before the reload checks, so failed runs
can be investigated. It cannot change GitHub releases. Check the run result,
commit and archive digest before using any artifact. For example, retrieve
one platform into a fresh private directory:

```sh
gh run download RUN_ID -R nchapman/retroflux -n candidates-windows-2025
age -d -i "$IDENTITY" -o candidates.tar.gz candidates.tar.gz.age
tar xzf candidates.tar.gz
(cd windows-x86_64 && shasum -a 256 -c SHA256SUMS)
```

**Keep these test directories private.** They aren't
installers or distribution archives and do not contain the required notices
and corresponding source. Follow the [packaging steps](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/core-packaging.md)
and the release gates below before shipping any binaries.

## Before tagging Retroflux

1. From a clean candidate run `mise run check` and `mise run coverage`.
   Review changes since the previous release and verify the pinned SDK revision.
   Never commit a path override or unreachable pin.
2. Verify each [emulator core](#emulator-cores) against its own
   [release gates](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/releases.md#before-tagging-a-core).
3. Run the desktop preflight, then test actual packaged binaries on each
   target: [library playback](library.md#launch-games), input, audio, persistence
   and headless replay.
   Record OS, toolchain, package hashes, results and skips. The opt-in
   [RetroArch oracle](compatibility.md#phase-3-retroarch-oracle) covers
   diagnostic fixtures on one platform, not the emulator releases.
4. Review native dependencies, notices, signing and source provenance. Keep
   private builds, recordings, firmware, saves and credentials out of source
   and archives. Prepare versioned archives, checksums and release notes;
   require explicit approval before pushing, tagging or publishing.

### Publishing binaries

A stable `vMAJOR.MINOR.PATCH` tag starts the [release workflow](../.github/workflows/release.yml)
for the frontend. Tag pushes publish the desktop downloads and **one signed
Android APK** together. Standalone core releases remain separate.
Use an annotated tag with public notes. Run qualification **before** pushing:
the [packaging jobs](../.github/workflows/package-release.yml) are independent of CI.

1. Validate the tag, workspace and lockfile, then archive the exact revision
   with vendored dependencies. No private ROMs, firmware or local profiles.
2. Build offline from that archive on all three desktops. Verify library
   metadata, headless playback and packaged notices. These checks don't
   substitute for real-device qualification. Linux also builds the [Android
   APK](android.md#prepare-a-release-apk) using the vendored SDK and locked
   emulator downloads. Check cold-cache builds and signing secrets before tagging.
3. Verify the complete set and create `SHA256SUMS`. For publication,
   check the tag again and upload source before
   binaries. Check GitHub's asset digests before
   publishing a new draft. Existing public releases can receive missing
   assets, but a different file with the same name stops publication.

For an existing tag, run **Actions → Release → Run workflow** on `main`,
enter the tag and leave **publish** off for a rehearsal. Enable it to
backfill an approved release. Do not move a tag to rerun packaging.
Verify the published assets, not just the CI result. The older v0.1.0
candidate recipe above is for historical reproduction only.
