//! A `.zst` file is one compressed file, not a directory. Like RetroArch
//! 5ebd916 (`libretro-common/file/archive_file_zstd.c`), treat it as an archive
//! whose only member is named by removing `.zst`, and require a stated size.

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;

use zstd::zstd_safe::get_frame_content_size;

use super::memory;

// Magic, descriptor, window, dictionary ID and content size (RFC 8878, 3.1.1).
const HEADER_BYTES: u64 = 18;

pub(super) fn is_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("zst")
}

pub(super) fn decode<T>(
    mut source: File,
    path: &Path,
    matches: impl Fn(&Path) -> bool,
    check: impl FnOnce(&str, u64) -> io::Result<u64>,
    mut consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| io::Error::other("path is not UTF-8"))?;
    if !matches(Path::new(name)) {
        return Err(io::Error::other(
            "no matching .zst content; keep the original extension, as in game.nes.zst",
        ));
    }
    let mut header = Vec::new();
    source
        .by_ref()
        .take(HEADER_BYTES)
        .read_to_end(&mut header)?;
    let size = get_frame_content_size(&header)
        .map_err(|_| io::Error::other("invalid .zst header"))?
        .ok_or_else(|| {
            io::Error::other(
                ".zst does not state its decoded size; compress from a file, not a pipe",
            )
        })?;
    let kept = check(name, size)?;
    source.rewind()?;
    // A second frame would exceed the stated size, which the consumer checks.
    let mut decoder = zstd::Decoder::new(source)?;
    decoder.window_log_max(window_log(memory::left(memory::available(), kept)?))?;
    consume(name, size, &mut decoder)
}

/// The largest window that fits in memory. libzstd supports 1 KiB to 2 GiB, or
/// 1 GiB on 32-bit systems.
fn window_log(available: Option<u64>) -> u32 {
    let max = if cfg!(target_pointer_width = "64") {
        31
    } else {
        30
    };
    available.map_or(max, |bytes| bytes.max(1).ilog2().clamp(10, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fits_available_memory() {
        assert_eq!(window_log(Some(0)), 10);
        assert_eq!(window_log(Some(600 << 20)), 29);
        assert_eq!(window_log(Some(u64::MAX)), window_log(None));
    }
}
