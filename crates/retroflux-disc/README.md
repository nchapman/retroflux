# retroflux-disc

Read-only CD and GD image primitives for Rust cores. This library describes
storage. The core decides which formats to accept, where a track starts in
**guest** time, what to play in a gap, when to report Q and how to bind states.
It does not require the SDK, a frontend or a particular drive model.

## Reading a CHD

```rust
use retroflux_disc::{Chd, fingerprint};
use std::{fs::File, io};

fn mount(mut file: File, size: u64) -> io::Result<([u8; 32], Chd)> {
    let id = fingerprint(&mut file, size, 64)?; // optional save key, not a content proof
    let mut image = Chd::from_reader(file)?;
    let first = image.tracks()[0].data_start();
    // Also check console-specific layout and signatures before accepting it.
    image.frame(first)?;
    image.read_ahead(1)?;
    Ok((id, image))
}
```

Use the open file and size from `PathContent` in both native and exported
cores. `frame(n)` borrows a
2448-byte physical frame including the 96 subcode bytes. No swaps or sector
conversion are applied. Use `tracks()` for ordered CHTR/CHT2/CHGT/CHGD
records. Each `offset` includes previous four-frame alignment; `data_start()`
skips the recorded pregap and `sectors()` also excludes GD `PAD`. `PGTYPE`
with a `V` prefix indicates stored frames. `POSTGAP` consumes no bytes.
The original tag, type and subtypes remain available for validation. Check
`last.next_offset() == header.frames` in cores requiring exact alignment and
no trailing space. Unknown non-track metadata is skipped.

The synchronous path accepts borrowed `Read + Seek` sources. For owned
`Send + 'static` sources `read_ahead(1..=32)` starts speculative decoding
when an extra CPU is available. `rest()` cancels queued reads, waits for
in-progress work and preserves completed buffers. `resume()` resumes at the
current position. Only demand reads publish a decode error; a bad prefetched
hunk doesn't spoil a later seek. `fills()` counts demanded cache fills and
`take_wait()` returns elapsed time waiting on the worker. Dropping the image
joins it. Keep image contents and length stable throughout the session.

## Sets and CUE

Both native and exported SDK cores receive an open `PathContent.file`.
[PathContent.source](../../docs/sdk-discs.md#keep-paths-for-startup-selection)
supplies the original path for metadata only. With just the handle,
`extension_hint(&file)` borrows it without reading or
seeking. It returns just a lowercase ASCII alphanumeric suffix (`.M3U` →
`"m3u"`). For example, use `extension_hint(&file).is_ok_and(|s| s == "m3u")`
to select a playlist reader. The hint can change after a rename, may differ
from the name selected by the host, and grants **no** access to siblings.
Verify descriptors with `RelativeFile` and validate the actual content.
A missing or unusable suffix, unavailable handle path or unsupported host
is an error, not a reason to reject a self-contained CHD: pass the original
handle to `Chd::from_reader` without requiring a hint.

```rust
use retroflux_disc::{Cue, Playlist, RelativeFile};
use std::{fs::File, io};

fn cue_set(list: File) -> io::Result<Vec<Cue>> {
    let mut list = RelativeFile::from_file(list)?;
    let playlist = Playlist::parse(&list.text(128 * 1024)?, 8)?;
    let mut discs = Vec::new();
    for name in playlist.entries {
        let mut sheet = list.relative(&name)?;
        let text = sheet.text(1 << 20)?;
        discs.push(Cue::mount(&text, |track| {
            if track.contains('/') {
                return Err(io::ErrorKind::InvalidData.into()); // siblings only
            }
            Ok(sheet.relative(track)?.file)
        })?);
    }
    Ok(discs)
}
```

For mixed sets dispatch on each entry's extension and validate its content.
To defer opening until insertion, keep the verified list and parsed names.
`extension_hint` and `RelativeFile::from_file` use handle paths on Apple
platforms and procfs on Linux/Android. `verify` accepts an absolute path and
matching open handle on Unix. Relative opens stay anchored to a directory
handle and reject links, non-regular files and traversal. A single leading
slash in M3U means the list's directory, never the system root. M3U is UTF-8,
at most 128 KiB, 99 entries or a lower caller limit, and non-recursive.
Descriptor text can retain its BOM for ID calculations. Compare its byte
length with `PathContent.size` if an SDK mount requires that invariant.

`Cue::mount` mounts BINARY/MOTOROLA/WAVE files. Resolve names relative to
the sheet, never with an unrestricted filesystem open. `CueSheet::parse` and `Playlist::parse` need no
filesystem. CUE accepts up to 99 sequential tracks and 1 MiB of UTF-8 text.
Track times are file-local. INDEX 00 is stored; PREGAP and POSTGAP are virtual.
Mixed INDEX 00 and PREGAP on one track, non-increasing or missing indexes,
unknown directives and partial binary sectors are deliberately rejected.

CUE directive and mount errors identify the line and applicable FILE and
TRACK ordinals (all one-based). For a malformed TRACK number the ordinal is
the expected one. Checks that run later point back to the declaration.
Mount errors don't echo filenames or directive text. Standalone `CueSheet::parse`
retains a simple basename when a FILE has no tracks, but omits paths.
`Cue::mount` retains a custom
resolver's `io::ErrorKind` but drops its potentially private message. Parsed
sheets still contain the original names and remarks; don't log them.

`read_sector(track_index, relative_frame, out)` uses a **zero-based** track
index and a signed offset from INDEX 01. Use the exact `sector_bytes()` size.
RIFF handling locates bounded sample data only, not audio conversion or format
validation. For custom playback use the retained handles and byte `offsets`.

## Positions and identities

Given a selected track, `Position::at(number, data, start, absolute)` takes
absolute frame times including lead-in. `q()` encodes index 00 countdown or
index 01 elapsed time, packed BCD, and CRC; `interleaved()` expands Q into
96 P–W bytes. Set `control_adr`, `index` or the times explicitly when modeling
a nonstandard response. Never use host completion time to choose the position.

`fingerprint()` hashes the supplied little-endian byte length and sampled
64 KiB windows with BLAKE3, then checks the length and rewinds. Choose a
budget of 2–64 windows per file.
The first and last windows are included, small files are covered in full,
and unsampled edits can collide. These are not SDK recording IDs. Preserve
existing state conventions, including domain separators and per-file budgets;
`header().prefix` is the original 124 bytes for header-based IDs.

## Bounds and dependencies

The CHD reader supports standalone v3–v5 images up to 4 GiB on disk and
2,000,000,000 logical bytes, with whole 2448-byte frames and hunks up to
1 MiB. Larger hunks, parent images, AV codecs, non-text legacy track tables,
metadata chains over 256 records, track records over 4096 bytes and alias
chains over 64 hops are deliberately unsupported. Maps and references are
validated at open; stored block checksums are checked when decoded. Sparse
uncompressed v5 hunks contain zeroes, not a read from the file header.
Panics in the decoder become I/O errors on unwind-enabled builds, not with
`panic=abort`. This is not a sandbox for native code.

The preflight follows the CHD layouts documented in MAME `src/lib/util/chd.h`
(74b9fae5a3ca3c99828fe41da154e3c84951414e) and the `chd` 0.4.0 API
(SnowflakePowered/chd-rs fcab65a097299f077aae1ac2158ac055c6a8815d,
BSD-3-Clause). Recheck header parsing, codec allocations, map expansion,
self-hunk recursion and `verify_block_crc` before upgrading. We check decoded
hunks locally instead of enabling that feature: `crc32fast` for legacy CRC-32
and slicing-by-16 for v5 CRC-16. `chd` still checks compressed map CRCs.
Synthetic tests need no game, firmware, CHD writer or external process.
