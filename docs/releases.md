# Retroflux releases

[Source v0.2.0](https://github.com/nchapman/retroflux/tree/v0.2.0) is available as a Git tag, not a binary release.
Follow the [quick start](../README.md#quick-start) to build the frontend or
[choose a native build](native-playback.md#choose-a-build). See the
[playtest notes](public-playtest.md) for scope and upgrade precautions.

## Install v0.1.0 binaries

**[Download v0.1.0](https://github.com/nchapman/retroflux/releases/tag/v0.1.0).**
Choose the ZIP for your operating system and CPU. Verify its SHA-256 using
`SHA256SUMS-linux` for Linux or `SHA256SUMS-binaries` for macOS and Windows.
Extract it into a new folder.
Keep the executables and Pulse together and follow `INSTALL.md` inside the
archive. Download emulator cores separately.

To build from the original source, download
`retroflux-0.1.0-source.tar.gz` and `SHA256SUMS` into the same
directory. Verify the archive with `shasum -a 256 -c SHA256SUMS` or
`sha256sum -c SHA256SUMS` before extracting it. Follow the
[build instructions](../README.md) from the extracted directory. Cargo fetches
the locked dependencies on the first build.

Retroflux versions the frontend, Lab and SDK together. Each
emulator is a separate product with its own version, changelog and release
approval. A core pins a full Retroflux commit; neither the libretro API version
nor a machine's snapshot version follows the product version. Record all four
identifiers in release notes. Don't bump snapshot formats for packaging changes.

## Build scope

| Target | Retroflux frontend and Lab | Independent core exports |
| --- | --- | --- |
| Windows x86-64 (MSVC) | Yes | `.dll` |
| Linux x86-64 | Yes | `.so` |
| macOS ARM64 | Yes | `.dylib` |
| Android ARM64 (`arm64-v8a`) | No | `.so` |

These are build targets, **not** compatibility claims. The manual
[desktop workflow](../.github/workflows/desktop-builds.yml) builds release
binaries, checks Pulse with Lab and runs it in the headless frontend. It
doesn't upload binaries, sign anything or publish a release. The independent
ports' manual export workflows check architecture and ABI symbols only.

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
cover ELF headers and required exported functions. The `.info` files come
from the paired desktop libraries, not Android execution. Test on a real
ARM64 device before distribution.

The manual [binary workflow](../.github/workflows/binary-candidates.yml)
runs the same recipe on three hosted desktops, adding Android on Linux.
Windows and Linux also run [paired save and reload checks](../tools/desktop_smoke.py)
with pinned RetroArch 1.22.2 builds and the generated probes. Ubuntu 24.04's
archive has 1.18.0, so CI verifies and installs the 1.22.2 `.deb` from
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
candidate archives for three days, before the windowed checks, so failed runs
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
   against both this source and the published revision. Review the changes
   since the previous release and record any changed SDK contracts.
2. Build all four ports against the candidate in isolated checkouts. Until
   the revision is available from the public Git remote, test overrides only
   in disposable workspaces. Never commit a path override or unreachable pin.
   Run the port tests, [compiled export checks](export-conformance.md), frozen
   acceptance and lifecycle checks, and compare the existing benchmarks.
3. Run the desktop preflight, then test actual packaged binaries on each
   target: windowed video, input, audio, persistence and headless replay.
   Record OS, toolchain, package hashes, results and skips. The opt-in
   [RetroArch oracle](compatibility.md#phase-3-retroarch-oracle) covers
   diagnostic fixtures on one platform, not the four emulator releases.
4. Review native dependencies, notices, signing and source provenance. Keep
   private builds, recordings, firmware, saves and credentials out of source
   and archives. Prepare versioned archives, checksums and release notes;
   require explicit approval before pushing, tagging or publishing.

### Publishing a source release

Pushing a stable `vMAJOR.MINOR.PATCH` tag now **publishes a GitHub Release**
in Retroflux and each of the six core repositories (NES, SNES, GB, GBA,
Genesis and PSX). Finish qualification before pushing: the [release workflow](../.github/workflows/release.yml)
runs independently of CI. Use an annotated tag with the public release notes.
The workflow checks the workspace version and remote commit, leaves existing
releases alone and publishes source only. It does not build or upload binaries.
Verify the tag's commit, the tagged manifest and the GitHub release page in
**each** repository. A successful CI run alone isn't proof of publication.

## After the SDK commit is public

Update the starter and each port's manifest, lockfile, Lab launcher and pin
references together. Rerun the clean gates without overrides. The same core
binary must work in Retroflux and RetroArch on desktop; verify Android on an
ARM64 device in RetroArch. Include reviewed `.info` metadata, license texts,
notices and complete corresponding source including dependencies and build
instructions for each GPL binary. Validate source rebuilds independently.
An individual core can remain unreleased without holding back another.
On macOS ARM64, run the [paired windowed check](compatibility.md#paired-core-playback)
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
