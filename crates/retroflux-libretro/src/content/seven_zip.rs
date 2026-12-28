use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Password};

use super::{MAX_ENTRIES, Pick, is_safe, memory, no_member};

// The parser charges decoded metadata separately from decoder dictionaries.
const HEADER_KIB: usize = 64 * 1024;
// 7-Zip's strongest preset uses 256 MiB on recent 64-bit versions.
const DECODER_KIB: u64 = 1024 * 1024;

fn decoder_kib(available: Option<u64>) -> usize {
    available.map_or(DECODER_KIB, |bytes| (bytes / 1024).min(DECODER_KIB)) as usize
}

fn invalid(error: sevenz_rust2::Error) -> io::Error {
    io::Error::other(format!("cannot extract .7z archive: {error}"))
}

fn select(
    files: &[ArchiveEntry],
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
) -> io::Result<usize> {
    if files.len() as u64 > MAX_ENTRIES {
        return Err(io::Error::other("too many 7z entries"));
    }
    let mut selected = None;
    let mut skipped = false;
    for (index, entry) in files.iter().enumerate() {
        let name = entry.name.as_str();
        if entry.is_directory || !matches(Path::new(name)) {
            continue;
        }
        // Skip Windows reparse points and Unix special files, including links.
        let kind = (entry.windows_attributes >> 16) & 0xf000;
        if entry.is_anti_item
            || entry.windows_attributes & 0x400 != 0
            || !matches!(kind, 0 | 0x8000)
            || !is_safe(name)
        {
            skipped = true;
            continue;
        }
        pick.consider(&mut selected, index, name)?;
    }
    let (index, name) = selected.ok_or_else(|| no_member(skipped))?;
    if files.iter().filter(|entry| entry.name == name).count() > 1 {
        return Err(io::Error::other("the game's name is repeated in the 7z"));
    }
    Ok(index)
}

pub(super) fn decode<T>(
    mut source: File,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
    check: impl FnOnce(&str, u64) -> io::Result<u64>,
    mut consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let password = Password::empty();
    let archive =
        Archive::read_with_memory_limit(&mut source, &password, HEADER_KIB).map_err(invalid)?;
    let index = select(&archive.files, pick, matches)?;
    let member = &archive.files[index];
    let kept = check(&member.name, member.size)?;
    let limit = decoder_kib(memory::left(memory::available(), kept)?);
    let block = archive.stream_map.file_block_index[index]
        .ok_or_else(|| io::Error::other("missing 7z member data"))?;
    // Solid blocks share a dictionary. Other entries are decoded and discarded.
    // Let the decoder finish the block to verify its checksum.
    let decoder =
        BlockDecoder::new_with_memory_limit(1, limit, block, &archive, &password, &mut source);
    let mut result = None;
    decoder
        .for_each_entries(&mut |entry, reader| {
            if entry.name == member.name {
                result = Some(consume(&entry.name, entry.size, reader)?);
            }
            Ok(true)
        })
        .map_err(|error| match error {
            sevenz_rust2::Error::Io(source, context) if context.is_empty() => source,
            other => invalid(other),
        })?;
    result.ok_or_else(|| io::Error::other("missing 7z member"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_fits_available_memory() {
        assert_eq!(decoder_kib(Some(5 * 1024)), 5);
        assert_eq!(decoder_kib(Some(u64::MAX)), decoder_kib(None));
    }

    #[test]
    fn skips_links_and_special_entries() {
        let entry = |attributes, is_anti_item| ArchiveEntry {
            windows_attributes: attributes,
            is_anti_item,
            ..ArchiveEntry::new_file("a.rom")
        };
        let game = ArchiveEntry::new_file("game.rom");
        for bad in [
            entry(0xa000 << 16, false), // symbolic link
            entry(0x1000 << 16, false), // pipe
            entry(0x400, false),        // reparse point
            entry(0, true),
        ] {
            let files = [bad, game.clone()];
            assert_eq!(select(&files, Pick::First, |_| true).unwrap(), 1);
            let error = select(&files[..1], Pick::First, |_| true).unwrap_err();
            assert!(error.to_string().contains("unsafe"), "{error}");
        }
        let regular = [entry(0x8000 << 16, false), game];
        assert_eq!(select(&regular, Pick::First, |_| true).unwrap(), 0);
    }
}
