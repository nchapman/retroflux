# v0.1 release qualification

**[v0.1.0](https://github.com/nchapman/retroflux/releases/tag/v0.1.0) is a source release.**
Download `retroflux-0.1.0-source.tar.gz` and `SHA256SUMS` into the same
directory. Verify the archive with `shasum -a 256 -c SHA256SUMS` or
`sha256sum -c SHA256SUMS` before extracting it. Follow the
[build instructions](../README.md) from the extracted directory. Cargo fetches
the locked dependencies on the first build. No prebuilt executables are included.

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
