# Retroflux releases

**[Download Retroflux v0.2.0](https://github.com/nchapman/retroflux/releases/tag/v0.2.0)**.
Choose the desktop ZIP for your CPU and operating system. Compare its SHA-256
with `SHA256SUMS` (`shasum -a 256 FILE`, `sha256sum FILE` or PowerShell
`Get-FileHash FILE`). Extract to a new directory and follow `INSTALL.md`.
Keep the frontend, Lab and Pulse together. The published v0.2.0 ZIP needs
separate emulator downloads. For new builds, put trusted libretro libraries
and their `.info` files in `Cores/` beside the executable. New frontend ZIPs
place the [Pulse export](../cores/pulse-libretro) there too. For interactive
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
| [Genesis](https://github.com/nchapman/retroflux-genesis/blob/v0.3.0/README.md) | Mega Drive / Genesis, Sega CD, Pico, Master System, Game Gear and SG-1000 | [v0.3.0](https://github.com/nchapman/retroflux-genesis/releases/tag/v0.3.0) | [Genesis Plus GX terms](https://github.com/nchapman/retroflux-genesis/blob/v0.3.0/LICENSE-Genesis-Plus-GX.txt). No sale or commercial use. Sega CD needs a matching regional BIOS. |
| [PSX](https://github.com/nchapman/retroflux-psx/blob/v0.3.0/README.md) | PlayStation | [v0.3.0](https://github.com/nchapman/retroflux-psx/releases/tag/v0.3.0) | [GPL-2.0-or-later](https://github.com/nchapman/retroflux-psx/blob/v0.3.0/NOTICE-Beetle). Supply your own compatible US BIOS. |
| [P8](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/README.md) | PICO-8 cartridge PNGs (`retroflux_p8`, formerly `retroflux_pico`) | [v0.2.0](https://github.com/nchapman/retroflux-p8/releases/tag/v0.2.0) | MIT. Uses a fallback font. See [FAKE-08 credits](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/NOTICE-FAKE-08) and [Retroflux notice](https://github.com/nchapman/retroflux-p8/blob/v0.2.0/NOTICE-Retroflux). |
| [DC](https://github.com/nchapman/retroflux-dc/blob/v0.1.0/README.md) | Dreamcast (technical preview) | [v0.1.0](https://github.com/nchapman/retroflux-dc/releases/tag/v0.1.0) | GPL-2.0-only. Standalone CHD and compatible graphics driver required for games. |
| [NG](https://github.com/nchapman/retroflux-ng/blob/v0.1.0/README.md) | Neo Geo MVS (technical preview) | [v0.1.0](https://github.com/nchapman/retroflux-ng/releases/tag/v0.1.0) | [FBNeo](https://github.com/nchapman/retroflux-ng/blob/v0.1.0/LICENSE-FBNeo) and Genesis Plus GX terms. Noncommercial only. Supply a non-merged game ZIP and `neogeo.zip`. |

DC and NG are separate downloads, not part of the Android or macOS app pins.
Back up saves before upgrading. PSX v0.3.0 can't load v0.2.1 snapshots;
keep your memory cards. For older NES and Genesis states, check the linked
core instructions for audio settings before loading a game.

When redistributing Genesis or NG, include complete source for the modified work
and its components (subject to the system exception). Preserve the notices,
including Musashi, Z80 and Blip Buffer.

Keep each core's library, metadata and notices together. Android downloads
are ARM64 libretro libraries, **not APKs**. The [Android frontend](android.md)
uses a local development key and isn't a distribution build. macOS packages
use ad hoc signing, not Developer ID or notarization.

For each product the matching `-source-vendored.tar.gz` contains the exact
tagged sources, locked dependencies, notices and `REBUILD.txt` for offline
builds. Provide this archive alongside redistributed core binaries. GitHub's
automatic source links omit dependencies. The [playtest notes](public-playtest.md)
describe scope and upgrade precautions.

Retroflux versions the frontend, Lab and SDK together. Each emulator has
its own version, release notes and approval process. A core pins a full
Retroflux commit; neither the libretro API version
nor a machine's snapshot version follows the product version. Record all four
identifiers in release notes. Don't bump snapshot formats for packaging changes.

## App emulator pins

The [Android](android.md#bundled-emulators) and [macOS](macos.md#build) builds
use `tools/bundled-cores.lock`. Each ARM64 entry records a release tag or
libretro build date and the SHA-256 of **both** the ZIP and the library before
packaging. Pulse is built from this checkout. Explicit local overrides are not
pinned.

Keep a backup of `.retroflux/bundled-cores/` outside the checkout. The build
rechecks each `<zip_sha256>.zip` there, including restored copies. On a cache
miss it tries the tagged GitHub asset or the [libretro buildbot](https://buildbot.libretro.com/nightly/).
The buildbot's [stable downloads](https://buildbot.libretro.com/stable/) list
app installers, not these individual cores. Its `latest` ZIPs get replaced:
**a fresh checkout may need the backup**. Restore the exact ZIPs or set
`RETROFLUX_BUNDLED_MIRROR` to an HTTPS directory containing the same digest-named
ZIPs to use instead of upstream. A mismatch stops the build; don't repin to
repair a cache. Review licenses, notices and source obligations before sharing
any archives.

To deliberately refresh all pins from upstream, run from the repository root:

```sh
python3 -B tools/bundled_cores.py update
git diff -- tools/bundled-cores.lock
python3 -B tools/test_bundled_cores.py
```

The updater resolves each latest GitHub release once and verifies its tagged
`SHA256SUMS`. For nightlies, it checks the library CRC against `.index-extended`
to detect a build changing mid-update. That CRC isn't authentication: review
the source and new hashes before trusting native code. Only a complete refresh
replaces the lock. Retain the matching cache alongside the reviewed pins;
the updater doesn't publish anything.

## Build scope

| Target | Retroflux frontend and Lab | Independent core exports |
| --- | --- | --- |
| Windows x86-64 (MSVC) | Yes | `.dll` |
| Linux x86-64 | Yes | `.so` |
| Linux ARMv7 hard-float | No desktop ZIP | `.so` |
| macOS ARM64 | Yes | `.dylib` |
| Android ARM64 (`arm64-v8a`) | No | `.so` |

These are build targets, **not** compatibility claims. The manual
[desktop workflow](../.github/workflows/desktop-builds.yml) builds release
binaries, checks Pulse with Lab and runs it in the headless frontend. It
doesn't upload binaries, sign anything or publish a release. The independent
ports' manual export workflows check architecture and ABI symbols only.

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
`retroflux-psx`. Genesis is a separate product only. In a trusted `pins.toml`,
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

The Linux check first runs the [independent diagnostic](../tests/test-core/src/lib.rs) without the SDK.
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
and corresponding source. Follow the [packaging steps](core-packaging.md)
and the release gates below before shipping any binaries.

## Before tagging Retroflux

1. From a clean candidate run `mise run check`, `mise run coverage` and
   `mise run scaffold:check`. Check that the [starter](scaffold.md) works
   against both this source and the published revision. For libretro ABI changes
   run `mise run bindings:check` against the vendored header. Review the changes
   since the previous release and record any changed SDK contracts.
2. Build each [emulator core](#emulator-cores) against the candidate in
   an isolated checkout. Until the revision is public, test overrides only
   in disposable workspaces. Never commit a path override or unreachable pin.
   Run the port tests, [compiled export checks](export-conformance.md), frozen
   acceptance and lifecycle checks, and compare the existing benchmarks.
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
for **separate products only**. Tag pushes also publish those separate releases.
Use an annotated tag with public notes. Run qualification **before** pushing:
the [packaging jobs](../.github/workflows/package-release.yml) are independent of CI.
Each core pins both the reusable workflow and the packaging scripts to the same
Retroflux commit. Update both references together when changing the recipe.

1. Validate the tag, workspace and lockfile, then archive the exact revision
   with vendored dependencies. No private ROMs, firmware or local profiles.
2. Build offline from that archive on all three desktops. Check metadata and
   exports, run ROM-free smoke tests where possible (PSX requires firmware)
   and inspect both cross-built libraries on Linux. **Linux ARM 32-bit**
   (`linux-armv7`) means ARMv7 hard-float for the Miyoo Mini's Cortex-A7,
   not x86 or Android. The Linux runner uses the [handheld SDK](miyoo-mini.md)
   for this target and the NDK for Android ARM64. These checks do not establish
   hardware compatibility or substitute for real-device qualification.
   Core releases **ignore [play profiles](pgo.md) by default**. To opt in,
   set `pgo: true` under `with:` in the core’s reusable workflow call and run
   the [profile check](pgo.md#keep-it-current) before tagging. When packaging manually, pass `--pgo`
   to both `release_source.py` and `release_build.py` so `REBUILD.txt` matches
   the binaries. The frontend always builds normally.

   Opting in requires at least one committed profile. Each target uses
   `libretro/pgo-<target-triple>.txt.gz` first, then `libretro/pgo.txt.gz`.
   Linux x86-64 accepts only the shared profile; a target override is an error.
   Without a matching profile the job logs that target and builds it without PGO.
   A stale target-specific profile fails the build, as does a stale shared
   profile when used on Linux x86-64.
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

## After the SDK commit is public

Update the starter and each port's manifest, lockfile, Lab launcher and pin
references together. Rerun the clean gates without overrides. The same core
binary must work in Retroflux and RetroArch on desktop; verify Android on an
ARM64 device in RetroArch. Include reviewed `.info` metadata, license texts,
notices and complete corresponding source including dependencies and build
instructions for each GPL binary. Validate source rebuilds independently.
An individual core can remain unreleased without holding back another.
On macOS ARM64, perform a [paired playback check](compatibility.md#paired-core-playback)
on the extracted library. Investigate a RetroArch failure as a possible SDK
or frontend defect even if the Retroflux run passed.

Use the [local packager](core-packaging.md) to assemble and verify a ZIP from
explicitly reviewed inputs. Official Core Downloader onboarding is separate
from downloadable archives.

## Rehearse an offline core build

Start with `git archive` of the exact approved core commit, extracted into an
empty staging directory. Record the revision alongside `Cargo.lock`. Don't
archive a working checkout: it can contain private configuration and content.
From the staged root, with no pre-existing Cargo configuration, run:

```sh
mkdir -p .cargo
cargo vendor --locked vendor > .cargo/config.toml
```

Keep Cargo's default directory names. The libretro host's [C build](../crates/retroflux-libretro/build.rs)
looks for `../retroflux-libretro-sys/libretro.h`. With `--versioned-dirs` the
export can build while a diagnostic or conformance example fails to compile.
Check that the generated configuration uses relative paths and the expected
Git revision. Add the SDK's root `LICENSE` from that revision separately;
vendoring individual crates doesn't include the repository-level notice.
Review the entire archive, including development and platform dependencies.

Include build instructions and toolchain versions. Extract the archive into a
new directory outside a checkout. Set `RETROFLUX_LAB` to the absolute path of
a trusted, separately provisioned Lab at the pinned revision. Use empty Cargo
and target directories and build from the extracted root. For example, for
NES on macOS ARM64:

```sh
export CARGO_HOME="$(mktemp -d)" CARGO_TARGET_DIR="$(mktemp -d)"
export CARGO_NET_OFFLINE=true
cargo build --frozen --release -p retroflux-nes-libretro
python3 -B tools/conformance.py --core "$CARGO_TARGET_DIR/release/libretroflux_nes_libretro.dylib"
```

Record hashes of the archive, library and generated metadata. This checks
rebuildability, not bit-for-bit reproducibility or permission to distribute
the archive.
