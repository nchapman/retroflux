use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Password};

use super::{MAX_ENTRIES, Pick, check_size};

// The parser charges decoded metadata separately from decoder dictionaries.
const HEADER_KIB: usize = 16 * 1024;
const DECODER_KIB: usize = 96 * 1024;

fn invalid(error: sevenz_rust2::Error) -> io::Error {
    io::Error::other(format!("cannot extract .7z archive: {error}"))
}

fn select(
    files: &[ArchiveEntry],
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
) -> io::Result<usize> {
    if files.len() > MAX_ENTRIES {
        return Err(io::Error::other("too many 7z entries"));
    }
    let mut names = HashSet::new();
    let mut selected = None;
    for (index, entry) in files.iter().enumerate() {
        let name = entry.name.as_str();
        // Reject Windows reparse points and Unix special files, including links.
        let kind = (entry.windows_attributes >> 16) & 0xf000;
        if entry.is_anti_item
            || entry.windows_attributes & 0x400 != 0
            || !matches!(kind, 0 | 0x4000 | 0x8000)
            || name.is_empty()
            || name.starts_with('/')
            || name.contains(['\\', ':', '\0'])
            || name.split('/').any(|part| part == "..")
        {
            return Err(io::Error::other("unsafe 7z entry"));
        }
        if !names.insert(name) {
            return Err(io::Error::other("duplicate 7z entry"));
        }
        if !entry.is_directory && matches(Path::new(name)) {
            pick.consider(&mut selected, index, name)?;
        }
    }
    selected
        .map(|(index, _)| index)
        .ok_or_else(|| io::Error::other("no matching 7z member"))
}

pub(super) fn decode<T>(
    mut source: File,
    pick: Pick,
    matches: impl Fn(&Path) -> bool,
    check: impl FnOnce(&str, u64) -> io::Result<()>,
    mut consume: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    check_size(source.metadata()?.len())?;
    let password = Password::empty();
    let archive =
        Archive::read_with_memory_limit(&mut source, &password, HEADER_KIB).map_err(invalid)?;
    let index = select(&archive.files, pick, matches)?;
    let member = &archive.files[index];
    check_size(member.size)?;
    check(&member.name, member.size)?;
    let block = archive.stream_map.file_block_index[index]
        .ok_or_else(|| io::Error::other("missing 7z member data"))?;
    // Solid blocks share a dictionary. Bound the whole decode, including discarded
    // entries, and let the decoder finish the block to verify its checksum.
    check_size(archive.blocks[block].get_unpack_size())?;
    let decoder = BlockDecoder::new_with_memory_limit(
        1,
        DECODER_KIB,
        block,
        &archive,
        &password,
        &mut source,
    );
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
