//! Content sizes come from files, so ask for memory in a way that can fail.

use std::io::{self, Read};

/// Memory that can be used without failing later, if the system reports it.
/// Linux lets a program reserve more than it can fill, then kills it.
pub(super) fn available() -> Option<u64> {
    if cfg!(any(target_os = "linux", target_os = "android")) {
        parse(&std::fs::read_to_string("/proc/meminfo").ok()?)
    } else {
        None
    }
}

fn parse(meminfo: &str) -> Option<u64> {
    let field = |name: &str| -> Option<u64> {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
        let kib: u64 = line.strip_suffix("kB")?.trim().parse().ok()?;
        kib.checked_mul(1024)
    };
    // Kernels before 3.14 don't report MemAvailable.
    Some(field("MemAvailable:")? + field("SwapFree:").unwrap_or(0))
}

fn not_enough(size: u64) -> io::Error {
    io::Error::other(format!("not enough memory to load {size} bytes"))
}

/// Memory left for a decoder besides `size` bytes of content, if known. Both
/// are held at once, and decoders fill their windows only as they go.
pub(super) fn left(available: Option<u64>, size: u64) -> io::Result<Option<u64>> {
    available
        .map(|available| available.checked_sub(size).ok_or_else(|| not_enough(size)))
        .transpose()
}

/// Read exactly `size` bytes, reaching the end so that decoders check them.
pub(super) fn read(mut reader: impl Read, size: u64) -> io::Result<Vec<u8>> {
    left(available(), size)?;
    let mut data = Vec::new();
    data.try_reserve_exact(usize::try_from(size).map_err(|_| not_enough(size))?)
        .map_err(|_| not_enough(size))?;
    reader.by_ref().take(size).read_to_end(&mut data)?;
    if data.len() as u64 != size || reader.read(&mut [0])? != 0 {
        return Err(super::size_mismatch());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_available_memory_and_swap() {
        let meminfo = "MemTotal:  9 kB\nMemAvailable:    3 kB\nSwapFree:        2 kB\n";
        assert_eq!(parse(meminfo), Some(5 * 1024));
        assert_eq!(parse("MemAvailable: 3 kB\n"), Some(3 * 1024));
        assert_eq!(parse("MemFree: 3 kB\n"), None);
        assert_eq!(parse("MemAvailable: many kB\n"), None);
    }

    #[test]
    fn decoders_get_what_the_content_leaves() {
        assert_eq!(left(Some(600), 400).unwrap(), Some(200));
        assert_eq!(left(None, 400).unwrap(), None);
        assert!(left(Some(399), 400).is_err());
    }

    #[test]
    fn requires_the_stated_size_and_reports_impossible_ones() {
        assert_eq!(read(&b"game"[..], 4).unwrap(), b"game");
        for size in [3, 5] {
            assert!(read(&b"game"[..], size).is_err(), "{size}");
        }
        let error = read(io::empty(), u64::MAX).unwrap_err();
        assert!(error.to_string().contains("not enough memory"), "{error}");
    }
}
