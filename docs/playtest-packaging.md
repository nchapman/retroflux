# Private desktop playtest: 0.2.0

Use [playtest_package.py](../tools/playtest_package.py) for local candidates,
not the [v0.1.0 archive builder](releases.md). The root workspace must be `0.2.0`.
Core versions remain independent. No snapshot formats or versions are rewritten.
Keep the entire output private. No installer, upload, tag or distribution
approval is produced.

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
  the player’s locked SDK Git checkout and dependencies for all workspaces,
  tests and platforms. Missing packages fail offline. Use a private temporary
  directory outside any checkout or Cargo configuration;
  allow space for vendoring, extraction and a cold release build. Keep build
  logs local; compiler diagnostics can include paths.
- Use a clean environment without custom wrappers, profiles, target overrides
  or injected Git configuration. Disconnect networking for isolation: offline
  Cargo is not a sandbox for arbitrary tools or build scripts. No external
  ROMs, firmware, keys, credentials, Lab installation or local presets are needed.

## Make a candidate

From the root, set the six shell variables below to the independently recorded
40-character lowercase commit IDs. Supply the **worktree roots**, not `.git`
directories. The output directory must not exist.

```sh
python3 -B tools/playtest_package.py \
  --pin retroflux "$ROOT_SHA" . \
  --pin gb "$GB_SHA" ../retroflux-gb \
  --pin gba "$GBA_SHA" ../retroflux-gba \
  --pin nes "$NES_SHA" ../retroflux-nes \
  --pin snes "$SNES_SHA" ../retroflux-snes \
  --pin psx "$PSX_SHA" ../retroflux-psx \
  --output target/private-rc1
```

The frontend and Lab load separate libretro libraries. No emulator is linked
into the executables. All six pins are mandatory. Genesis is excluded; its
non-commercial and file-specific terms require separate handling. PSX metadata
identifies the required user-supplied BIOS; none is included. Use the original
recipe for older archives, not this layout. For a reviewed release built from
independent product source archives see [desktop bundles](releases.md#offline-desktop-bundle).

Use `--source-only` to stop before compilation, e.g. to retain the archive
before an expensive rebuild. The builder checks HEAD and Git status (including
untracked, non-ignored files), then exports commits with `git archive`. It
never copies worktree directories. The builder exports the SDK revision
from the player's lockfile into `retroflux/sdk/` and records `sdk_revision`
in `SOURCE.json`. Lab and Pulse build from that SDK. In the temporary exports
only, the ports' Git dependencies become relative paths to the same SDK,
not to the player crates. Older combined workspaces supply those crates
from `retroflux/` directly. No frontend manifest is rewritten. Cargo
reconciles locks offline; registry packages must match a name, version,
source and checksum from the input locks. One
`cargo vendor --frozen` covers every selected workspace. The archive includes
that relative Cargo configuration, adjusted locks and manifests, `SOURCE.json`
and `REBUILD.txt`. Entries are sorted with normalized ownership, modes and
timestamps. Compare source hashes using the same inputs, toolchain, platform
and compression environment; no bit-identical binary claim is made.

## Verify and rebuild

```sh
stage=target/private-rc1/retroflux-0.2.0
(cd "$stage" && shasum -a 256 -c SHA256SUMS)
# Linux: sha256sum -c SHA256SUMS. Use an independently trusted source hash.
python3 -B tools/playtest_package.py \
  --source "$stage/retroflux-0.2.0-source-vendored.tar.gz" \
  --sha256 "$SOURCE_SHA256" --output target/private-rebuild
```

Both build paths use a fresh extraction, empty Cargo home and new target
outputs. The second command does not need Git worktrees or a populated cache.
Use the same trusted packaging tools. For a manual Cargo-only rebuild see
`REBUILD.txt` inside the archive. Never execute untrusted archives, even if
they match their own checksums.

The platform folder holds `retroflux`, `retroflux-lab`, `BUILD.json`,
`notices/` and `Cores/`. Keep `Cores/` beside the executables. It contains
Pulse and the five emulator libraries with Lab-generated emulator `.info`
files. Check commits, workspace versions, source hash and target. Pulse and
GB, GBA, NES and SNES must pass Lab conformance with state and save checks
plus 60 headless frames. Original probe cartridges are generated only in
scratch space. PSX gets library-header and metadata checks only. On macOS
the libraries have `@rpath` IDs and ad hoc
signatures, verified along with the executables; no notarization.

Keep source and notices together. The notices directory collects license and
notice files, including the SDK, font, libretro header and vendored notices;
it is not a legal determination. Review file-specific terms and the complete
source before any sharing. Filename and private-path guards are backstops,
not secret detection: inspect the approved inputs, dependency cache and
artifacts. Windowed play, real devices, compatibility, licensing and other
[release gates](releases.md) remain separate.

Run the focused synthetic checks with `python3 -B tools/playtest_tests.py`.
