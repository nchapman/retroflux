# Package a core locally

Use Python 3.11+ (standard library only; `py -3.11` on Windows). The
[packager](../tools/package_core.py) doesn't build, load, sign or upload
anything. Start with a trusted prebuilt core and its reviewed
[Lab metadata](export-conformance.md). Follow the port's release gates;
packaging isn't clearance to distribute.

## Create the ZIP

From this checkout, point `c` at your reviewed inputs. Use a **new** output
folder per run. Example for NES on macOS ARM64:

```sh
c=target/candidate
mise run package:core -- \
  --core "$c/retroflux_nes_libretro.dylib" \
  --info "$c/retroflux_nes_libretro.info" \
  --version 0.1.0 --target macos-arm64 \
  --license "$c/LICENSE" --notice "$c/NOTICE" \
  --notice "$c/LICENSE-Retroflux-SDK" --notices-dir "$c/notices" \
  --revision "$c/REVISION" --source target/retroflux-nes-0.1.0-source.tar.gz \
  --output-dir target/packages/nes-mac
```

| `--target` | Packaged library for NES |
| --- | --- |
| `windows-x86_64` | `retroflux_nes_libretro.dll` |
| `linux-x86_64` | `retroflux_nes_libretro.so` |
| `linux-armv7` (ARMv7 hard-float) | `retroflux_nes_libretro.so` |
| `macos-arm64` | `retroflux_nes_libretro.dylib` |
| `android-arm64` | `retroflux_nes_libretro_android.so` |

- Supply the distribution filename or Cargo's `lib`-prefixed Unix output
  (`libretroflux_nes_libretro.so` on Android). The script checks the shared
  library header and CPU, not exports, OS compatibility or identity.
- Link Android cores for devices with 16 KB memory pages. The script refuses
  smaller alignments. The release tools do this for you; for your own build, set
  `CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-Clink-arg=-Wl,-z,max-page-size=16384"`.
- Use `<id>_libretro.info` on **all** targets. This supports Lab's emulator
  format with a license, content extensions and no firmware. `corename`
  lowercased with spaces and hyphens changed to underscores must match the ID.
  `display_version` must equal `--version` (`X.Y.Z`).
- Provide `LICENSE` (also accepts `LICENSE.txt`, `LICENSE.md` or `COPYING`),
  one or more `--notice` files and a dedicated, nonempty `--notices-dir`.
  Every direct entry goes under `notices/`. Use UTF-8 text and portable
  names like `NOTICE-Retroflux`, `LICENSE-MIT` or `crate-v1.0.0-LICENSE.txt`.
  Unexpected entries, subdirectories, symlink inputs and duplicate archive
  names fail the run. No checkout or sibling directory is collected.
- `--revision` optionally includes `REVISION` (40 lowercase hex digits).
  `--source` optionally **hashes only** a matching `-source.tar.gz` or
  `-source.zip` (also accepts suffixes like `-source-test.tar.gz`). Prepare,
  review and [rebuild the corresponding source](releases.md#rehearse-an-offline-core-build)
  separately. A checksum doesn't meet GPL source obligations.

Work in trusted, stable directories. Review every input, including embedded
paths in the binary and text. Name and format checks can't detect secrets,
private content, missing attribution or an unrelated build. Keep drafts local.

## Verify and install

The example writes `retroflux-nes-0.1.0-macos-arm64.zip` and `SHA256SUMS`.
The ZIP uses sorted entries, fixed timestamps and permissions, and no
compression. The script reopens it and compares every entry to the staged
bytes before writing external checksums. Discard outputs from failed runs.

Verify against trusted hashes before loading native code. Put the separate
source archive alongside the ZIP if listed. From the output directory:

```sh
shasum -a 256 -c SHA256SUMS
python3 -m zipfile -e retroflux-nes-0.1.0-macos-arm64.zip unpacked
(cd unpacked && shasum -a 256 -c SHA256SUMS)
```

Use `sha256sum -c` on Linux or compare `Get-FileHash -Algorithm SHA256`
results on Windows. Keep notices with the package. On desktop, install the
extracted library in `ROOT/Cores/` and open your own content from
[`retroflux ui ROOT`](library.md#launch-games). In
RetroArch, install the library in the configured cores directory and `.info`
in the core info directory, then load the core and content. For Android use
RetroArch's **Install or Restore a Core** with the extracted `_android.so`.
Test on each actual target before seeking [release approval](releases.md).
