# Private desktop playtest: 0.2.0-rc.1

Use [playtest_package.py](../tools/playtest_package.py) for local candidates,
not the [v0.1.0 archive builder](releases.md). The root workspace must be `0.2.0-rc.1`.
Core versions remain independent. No snapshot formats or versions are rewritten.
Keep the entire output private. No installer, upload, tag or distribution
approval is produced.

## Finder playtest

After making a native macOS package as described below, use Swift 6 and the
Apple command line tools on Apple silicon to wrap the **trusted local** player:

```sh
python3 -B tools/mac_playtest.py target/private-rc1/retroflux-0.2.0-rc.1 target/finder-playtest
open target/finder-playtest/Retroflux.app
```

Use a fresh output directory. The wrapper checks the source, metadata, notices
and player against the supplied checksums, embeds the player and notices, and
verifies the ad-hoc signature after unzipping. It does not establish provenance:
use the checkout and package you built, not an arbitrary download. Keep the
vendored source with the original private package. Neither the app nor its ZIP
is for redistribution. See [controls and saves](native-playback.md#play-on-a-mac).

## Prepare the inputs

- Use Python 3.12+, Git, Rust and Cargo 1.99.0 on a native macOS ARM64,
  Linux x86-64 GNU or Windows x86-64 MSVC host. Ensure these are on `PATH`
  **outside** the checkout too. Install the [desktop prerequisites](../README.md#quick-start)
  and Clang with ARMv4T support for the GBA build and original assembly probe.
  On macOS use Xcode Command Line Tools including `install_name_tool` and
  `codesign`; on Windows use a developer shell, short paths and a private ACL.
- Start with trusted, complete local worktrees at approved commits. Do not
  derive the expected pins from moving branches during the run. The inputs
  execute native code. Use a trusted, already populated Cargo cache including
  dev and other-platform dependencies. Missing packages fail offline. Use a
  private temporary directory outside any checkout or Cargo configuration;
  allow space for vendoring, extraction and a cold release build. Keep build
  logs local; compiler diagnostics can include paths.
- Use a clean environment without custom wrappers, profiles, target overrides
  or injected Git configuration. Disconnect networking for isolation: offline
  Cargo is not a sandbox for arbitrary tools or build scripts. No external
  ROMs, firmware, keys, credentials, Lab installation or local presets are needed.

## Make a candidate

From the root, set the five shell variables below to the independently recorded
40-character lowercase commit IDs. Supply the **worktree roots**, not `.git`
directories. The output directory must not exist.

```sh
python3 -B tools/playtest_package.py \
  --pin retroflux "$ROOT_SHA" . \
  --pin gb "$GB_SHA" ../retroflux-gb \
  --pin gba "$GBA_SHA" ../retroflux-gba \
  --pin nes "$NES_SHA" ../retroflux-nes \
  --pin snes "$SNES_SHA" ../retroflux-snes \
  --output target/private-rc1
```

Add `--pin genesis "$GENESIS_SHA" ../retroflux-genesis` and/or
`--pin psx "$PSX_SHA" ../retroflux-psx` **only** for explicitly selected
technical previews. Genesis Plus GX has non-commercial and file-specific
terms. PSX metadata identifies the required user-supplied BIOS; none is
included. Neither preview gets a playback qualification from packaging.
For [native playback](native-playback.md), use the guest revisions tested
there, including PSX `fe830e6ac08d03b4e108219e8a87c9051153d4f0` for mounted
disc identity. New desktop packages link the Nintendo cores by default and
any selected previews into **the executable**, not just the separate exports.
Removing a preview library does not remove it from that executable.

Use `--source-only` to stop before compilation, e.g. to retain the archive
before an expensive rebuild. The builder checks HEAD and Git status (including
untracked, non-ignored files), then exports commits with `git archive`. It
never copies worktree directories. In those temporary exports only, the
frontend's native core dependencies and the ports' Git SDK dependencies become
relative paths to the selected siblings. These explicit pins take precedence
over the original Git edges. Cargo reconciles locks offline; registry packages
must match a name, version, source and checksum from the input locks. One
`cargo vendor --frozen` covers every selected workspace. The archive includes
that relative Cargo configuration, adjusted locks and manifests, `SOURCE.json`
and `REBUILD.txt`. Entries are sorted with normalized ownership, modes and
timestamps. Compare source hashes using the same inputs, toolchain, platform
and compression environment; no bit-identical binary claim is made.

## Verify and rebuild

```sh
stage=target/private-rc1/retroflux-0.2.0-rc.1
(cd "$stage" && shasum -a 256 -c SHA256SUMS)
# Linux: sha256sum -c SHA256SUMS. Use an independently trusted source hash.
python3 -B tools/playtest_package.py \
  --source "$stage/retroflux-0.2.0-rc.1-source-vendored.tar.gz" \
  --sha256 "$SOURCE_SHA256" --output target/private-rebuild
```

Both build paths use a fresh extraction, empty Cargo home and new target
outputs. The second command does not need Git worktrees or a populated cache.
Use the same trusted packaging tools. For a manual Cargo-only rebuild see
`REBUILD.txt` inside the archive. Never execute untrusted archives, even if
they match their own checksums.

The platform folder holds `retroflux`, `retroflux-lab`, Pulse, the four
exports and Lab-generated core `.info` files, `BUILD.json`, `notices/` and
any selected `technical-previews/`. Check the commits, workspace versions,
source hash and target. Pulse and the four standard cores must pass Lab
conformance with state and save checks plus 60 headless frames. Original probe
cartridges are generated only in scratch space. Previews get library-header
and metadata checks only. On macOS the libraries have `@rpath` IDs and ad hoc
signatures, verified along with the executables; no notarization.

Keep source and notices together. The notices directory collects license and
notice files, including the SDK, font, libretro header and vendored notices;
it is not a legal determination. Review file-specific terms and the complete
source before any sharing. Filename and private-path guards are backstops,
not secret detection: inspect the approved inputs, dependency cache and
artifacts. Windowed play, real devices, compatibility, licensing and other
[release gates](releases.md) remain separate.

Run the focused synthetic checks with `python3 -B tools/playtest_tests.py`.
