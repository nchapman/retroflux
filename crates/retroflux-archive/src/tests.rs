use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

use super::*;

fn load_game(path: &Path) -> io::Result<Vec<u8>> {
    read_archive_member(path, &["rom".into(), "BIN".into()]).map(|(_, data)| data)
}

fn fails(path: &Path, expected: &str) {
    let error = load_game(path).unwrap_err();
    assert!(error.to_string().contains(expected), "{error}");
}

fn archive(dir: &TempDir, names: &[&str]) -> PathBuf {
    let path = dir.path().join("fixture.ZiP");
    let mut writer = ZipWriter::new(File::create(&path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for &name in names {
        writer.start_file(name, options).unwrap();
        writer.write_all(name.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    path
}

fn seven_zip(dir: &TempDir, names: &[&str]) -> PathBuf {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, SourceReader};
    let path = dir.path().join("fixture.7Z");
    let mut writer = ArchiveWriter::new(File::create(&path).unwrap()).unwrap();
    writer
        .push_archive_entries(
            names
                .iter()
                .map(|name| ArchiveEntry::new_file(name))
                .collect(),
            names
                .iter()
                .map(|name| SourceReader::new(name.as_bytes()))
                .collect(),
        )
        .unwrap();
    writer.finish().unwrap();
    path
}

fn zstandard(dir: &TempDir, name: &str, data: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    let mut encoder = zstd::Encoder::new(File::create(&path).unwrap(), 3).unwrap();
    encoder.include_checksum(true).unwrap();
    encoder
        .set_pledged_src_size(Some(data.len() as u64))
        .unwrap();
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap();
    path
}

#[test]
fn zip_members_may_use_the_methods_that_retroarch_reads() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("fixture.zip");
    let data = [7; 4096];
    let write = |method, game: &[u8]| {
        let options = SimpleFileOptions::default();
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file("game.rom", options.compression_method(method))
            .unwrap();
        writer.write_all(game).unwrap();
        writer
            .start_file(
                "note.txt",
                options.compression_method(CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(&data).unwrap();
        writer.finish().unwrap().into_inner()
    };
    let window = |method, bytes: &[u8]| {
        let mut zip = ZipArchive::new(io::Cursor::new(bytes)).unwrap();
        let mut header = Vec::new();
        let member = zip.by_index_raw(0).unwrap();
        member.take(9).read_to_end(&mut header).unwrap();
        window_size(method, &header, u64::MAX)
    };
    let loads = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let content = load_game(&path).unwrap();
        assert_eq!(content, data);
    };
    for method in [CompressionMethod::BZIP2, CompressionMethod::ZSTD] {
        loads(&write(method, &data));
    }

    // The ZIP library can't write the others. Deflate64's uncompressed blocks
    // are simple: a final-block flag, the length and its complement, then the
    // data. The LZMA stream is from Python's zipfile.
    let mut deflate64 = vec![1];
    deflate64.extend(4096u16.to_le_bytes());
    deflate64.extend((!4096u16).to_le_bytes());
    deflate64.extend(data);
    let lzma = [
        0x09, 0x04, 0x05, 0x00, 0x5d, 0x00, 0x00, 0x80, 0x00, 0x00, 0x03, 0xef, 0xfb, 0xbf, 0xfe,
        0xa3, 0xb1, 0x5e, 0xe5, 0xf8, 0x3f, 0xb2, 0xaa, 0x26, 0x55, 0xf8, 0x68, 0x70, 0x41, 0x70,
        0x15, 0x0e, 0xe4, 0x09, 0x30, 0xff, 0xff, 0xb5, 0x2c, 0x00, 0x00,
    ];
    for (method, stream) in [(9u16, deflate64.as_slice()), (14, &lzma)] {
        let mut bytes = write(CompressionMethod::Stored, stream);
        let game = directory_start(&bytes);
        let note = game + 46 + "game.rom".len() + usize::from(le16(&bytes, game + 30));
        bytes[game + 10..game + 12].copy_from_slice(&method.to_le_bytes());
        bytes.copy_within(note + 16..note + 20, game + 16); // CRC
        bytes.copy_within(note + 24..note + 28, game + 24); // size
        loads(&bytes);
        if method == 14 {
            assert_eq!(window(CompressionMethod::LZMA, &bytes), 8 << 20);
        }
    }
    let bytes = write(CompressionMethod::ZSTD, &data);
    assert!((1024..=128 << 20).contains(&window(CompressionMethod::ZSTD, &bytes)));
}

#[test]
fn zip_windows_come_from_the_compressed_data() {
    let lzma = [9, 4, 5, 0, 0x5d, 0, 0, 0, 0xe0];
    // Exponent 13 and mantissa 4: 8 MiB and four eighths more.
    let zstd = [0x28, 0xb5, 0x2f, 0xfd, 0, 13 << 3 | 4, 0, 0, 0];
    let segment = [0x28, 0xb5, 0x2f, 0xfd, 0x20, 0, 0, 0, 0];
    for (method, header, size, window) in [
        (CompressionMethod::LZMA, lzma, u64::MAX, 0xe000_0000),
        (CompressionMethod::LZMA, lzma, 700, 700),
        (CompressionMethod::ZSTD, zstd, u64::MAX, 12 << 20),
        (CompressionMethod::ZSTD, segment, 700, 700),
        (CompressionMethod::DEFLATE, lzma, u64::MAX, 0),
    ] {
        assert_eq!(window_size(method, &header, size), window, "{method:?}");
    }
    assert_eq!(window_size(CompressionMethod::LZMA, &[], 700), 0);
}

// Move the counts and offsets of a ZIP32 footer into ZIP64 records.
fn zip64(mut bytes: Vec<u8>) -> Vec<u8> {
    let mut footer = bytes.split_off(bytes.len() - 22);
    let end = bytes.len() as u64;
    let entries = u64::from(le16(&footer, 8));
    bytes.extend(b"PK\x06\x06");
    bytes.extend(44u64.to_le_bytes());
    bytes.extend([45, 0, 45, 0]);
    bytes.extend([0; 8]);
    for value in [
        entries,
        entries,
        le32(&footer, 12).into(),
        le32(&footer, 16).into(),
    ] {
        bytes.extend(u64::to_le_bytes(value));
    }
    bytes.extend(b"PK\x06\x07\0\0\0\0");
    bytes.extend(end.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    footer[8..20].fill(0xff);
    bytes.extend(footer);
    bytes
}

#[test]
fn zip64_directories_load_and_are_checked() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom", "note.txt"]);
    let bytes = zip64(fs::read(&path).unwrap());
    fs::write(&path, &bytes).unwrap();
    let content = load_game(&path).unwrap();
    assert_eq!(content, b"game.rom");

    let record = bytes.len() - 22 - 20 - 56;
    for offset in [
        record + 4,       // record size
        record + 16,      // disk
        record + 24,      // entries on this disk
        record + 40,      // directory size
        record + 48,      // directory offset
        record + 56 + 8,  // record offset
        record + 56 + 16, // disks
    ] {
        let mut malformed = bytes.clone();
        malformed[offset] += 1;
        fs::write(&path, malformed).unwrap();
        fails(&path, "ZIP directory");
    }
}

#[test]
fn rejects_missing_and_unsafe_members() {
    let dir = TempDir::new().unwrap();
    fails(&archive(&dir, &["note.txt"]), "no matching");
    for bad in ["../a.rom", "a/../b.rom", "/absolute.rom", "..\\a.rom"] {
        fails(&archive(&dir, &["note.txt", bad]), "unsafe");
    }
    // The writer refuses repeated names, so rename an entry afterwards.
    let path = archive(&dir, &["a.rom", "b.rom", "c.rom"]);
    let bytes = fs::read(&path).unwrap();
    let rename = |from: &[u8], to: &[u8]| {
        let mut bytes = bytes.clone();
        let start = directory_start(&bytes);
        let at = bytes[start..]
            .windows(from.len())
            .position(|name| name == from)
            .unwrap();
        bytes[start + at..][..to.len()].copy_from_slice(to);
        fs::write(&path, bytes).unwrap();
    };
    rename(b"b.rom", b"a.rom");
    fails(&path, "repeated");
    assert!(read_archive_member_exact(&path, "a.rom", 5).is_err());
    rename(b"c.rom", b"b.rom");
    assert!(load_game(&path).is_ok());
    assert!(read_archive_member_exact(&path, "b.rom", 5).is_err());
    assert_eq!(
        read_archive_member_exact(&path, "a.rom", 5).unwrap().1,
        b"a.rom"
    );
}

#[test]
fn repeated_zip_names_include_unicode_paths() {
    let dir = TempDir::new().unwrap();
    // The field is written as a placeholder ID, which the writer allows.
    let load = |entries: [(&str, &str); 2]| {
        let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
        for (index, (raw, unicode)) in entries.iter().enumerate() {
            let mut options = zip::write::FullFileOptions::default();
            let mut field = vec![1, 0, 0, 0, 0];
            field.extend(unicode.as_bytes());
            options.add_extra_field(0x7777, field, true).unwrap();
            writer.start_file(format!("{index}.rom"), options).unwrap();
            writer.write_all(raw.as_bytes()).unwrap();
        }
        let mut bytes = writer.finish().unwrap().into_inner();
        let mut at = directory_start(&bytes);
        for (raw, _) in entries {
            bytes[at + 46..at + 51].copy_from_slice(raw.as_bytes());
            let extra = usize::from(le16(&bytes, at + 30));
            let field = at + 51;
            assert_eq!(le16(&bytes, field), 0x7777);
            bytes[field..field + 2].copy_from_slice(&0x7075u16.to_le_bytes());
            // The field needs the CRC of the plain name, which is the content.
            bytes.copy_within(at + 16..at + 20, field + 5);
            at = field + extra;
        }
        let path = dir.path().join("unicode.zip");
        fs::write(&path, bytes).unwrap();
        load_game(&path)
    };
    // Tools replace characters that the plain name can't hold.
    assert!(load([("_.rom", "é.rom"), ("_.rom", "ü.rom")]).is_ok());
    assert!(load([("a.rom", "a.rom"), ("b.rom", "b.rom")]).is_ok());
    let error = load([("a.rom", "game.rom"), ("b.rom", "game.rom")])
        .err()
        .unwrap();
    assert!(error.to_string().contains("repeated"), "{error}");
}

#[test]
fn rejects_symlinks_and_excessive_entry_counts() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("fixture.zip");
    let options = SimpleFileOptions::default();
    let mut writer = ZipWriter::new(File::create(&path).unwrap());
    writer
        .add_symlink("game.rom", "other.rom", options)
        .unwrap();
    writer.finish().unwrap();
    fails(&path, "unsafe");

    let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
    for index in 0..=MAX_ENTRIES {
        writer.add_directory(index.to_string(), options).unwrap();
    }
    let mut bytes = writer.finish().unwrap().into_inner();
    fs::write(&path, &bytes).unwrap();
    fails(&path, "too many");

    // The count must fail before even the first directory entry is parsed.
    let start = directory_start(&bytes);
    bytes[start] = 0;
    fs::write(&path, bytes).unwrap();
    fails(&path, "too many");
}

// Fixtures without archive comments end in the 22-byte ZIP32 footer.
fn directory_start(bytes: &[u8]) -> usize {
    let footer = &bytes[bytes.len() - 22..];
    u32::from_le_bytes(footer[16..20].try_into().unwrap()) as usize
}

#[test]
fn accepts_entry_limit_long_comment_and_zip64_member() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("fixture.zip");
    let mut writer = ZipWriter::new(io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 1..MAX_ENTRIES {
        writer.add_directory(index.to_string(), options).unwrap();
    }
    writer.set_comment("x".repeat(u16::MAX as usize)).unwrap();
    writer
        .start_file("game.rom", options.large_file(true))
        .unwrap();
    writer.write_all(b"game").unwrap();
    fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
    assert_eq!(load_game(&path).unwrap(), b"game");
}

#[test]
fn rejects_undercounted_directory() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom", "notes.txt"]);
    let mut bytes = fs::read(&path).unwrap();
    let end = bytes.len() - 22;
    // Both counts agree but omit the last directory entry.
    bytes[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
    fs::write(&path, bytes).unwrap();
    fails(&path, "ZIP directory");
}

#[test]
fn rejects_inconsistent_or_truncated_zip_metadata() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom"]);
    let bytes = fs::read(&path).unwrap();
    let end = bytes.len() - 22;
    let start = directory_start(&bytes);
    for offset in [
        end + 4,    // nonzero disk
        end + 8,    // mismatched entry counts
        end + 16,   // shifted directory
        end + 20,   // missing archive comment
        start + 28, // name extends past directory
    ] {
        let mut malformed = bytes.clone();
        malformed[offset] += 1;
        fs::write(&path, malformed).unwrap();
        fails(&path, "ZIP directory");
    }
    fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    fails(&path, "ZIP directory");
}

#[test]
fn does_not_fall_back_to_earlier_footer() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom"]);
    let mut bytes = fs::read(&path).unwrap();
    let mut footer = bytes[bytes.len() - 22..].to_vec();
    // A second, abutting directory with a missing first header. zip would
    // skip this footer and open the earlier archive instead.
    footer[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    let size = u32::from_le_bytes(footer[12..16].try_into().unwrap());
    bytes.resize(bytes.len() + size as usize, 0);
    bytes.extend_from_slice(&footer);
    fs::write(&path, bytes).unwrap();
    fails(&path, "ZIP directory");
}

#[test]
fn rejects_oversized_directory_and_empty_member_before_decoding() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom"]);
    let mut bytes = fs::read(&path).unwrap();
    let start = directory_start(&bytes);
    bytes[start + 24..start + 28].copy_from_slice(&[0; 4]);
    fs::write(&path, &bytes).unwrap();
    fails(&path, "empty");

    let mut footer = bytes.split_off(bytes.len() - 22);
    let size = MAX_DIRECTORY_BYTES + 1;
    footer[12..16].copy_from_slice(&(size as u32).to_le_bytes());
    bytes.resize(start + size as usize, 0);
    bytes.extend_from_slice(&footer);
    fs::write(&path, bytes).unwrap();
    fails(&path, "ZIP directory too large");
}

#[test]
fn bounds_actual_reads_even_when_declared_size_is_wrong() {
    assert!(copy_checked(io::empty(), 1, io::sink()).is_err());
    let mut bytes = Vec::new();
    assert!(copy_checked(io::repeat(42), 4, &mut bytes).is_err());
    assert_eq!(bytes, [42; 5]);
}

#[test]
fn exact_names_are_not_playback_choices_or_normalized_paths() {
    let dir = TempDir::new().unwrap();
    let names = ["dir/game.rom", "dir/GAME.ROM", "../bad.rom"];
    for path in [archive(&dir, &names), seven_zip(&dir, &names)] {
        assert_eq!(load_game(&path).unwrap(), b"dir/game.rom");
        let expected = "dir/GAME.ROM";
        assert_eq!(
            read_archive_member_exact(&path, expected, expected.len() as u64).unwrap(),
            (expected.into(), expected.as_bytes().to_vec())
        );
        for missing in [
            "GAME.ROM",
            "dir/Game.rom",
            "dir//GAME.ROM",
            "dir/./GAME.ROM",
            "../bad.rom",
        ] {
            assert!(
                read_archive_member_exact(&path, missing, 100).is_err(),
                "{missing}"
            );
        }
    }
    let path = seven_zip(&dir, &["game.rom", "game.rom"]);
    assert!(read_archive_member_exact(&path, "game.rom", 8).is_err());
    let path = zstandard(&dir, "Game.rom.zst", b"cartridge");
    assert_eq!(
        read_archive_member_exact(&path, "Game.rom", 9).unwrap().1,
        b"cartridge"
    );
    assert!(read_archive_member_exact(&path, "game.rom", 9).is_err());
}

#[test]
fn exact_limit_precedes_decoding_and_does_not_bypass_validation() {
    let dir = TempDir::new().unwrap();
    let name = "game.rom";
    for path in [
        archive(&dir, &[name]),
        seven_zip(&dir, &[name]),
        zstandard(&dir, "game.rom.zst", name.as_bytes()),
    ] {
        let mut bytes = fs::read(&path).unwrap();
        let corrupt = match extension(&path) {
            "ZiP" => directory_start(&bytes) + 16, // member CRC
            "7Z" => 32,                            // first packed byte
            _ => bytes.len() - 1,                  // frame checksum
        };
        bytes[corrupt] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        let error = read_archive_member_exact(&path, name, 7).unwrap_err();
        assert!(error.to_string().contains("limit"), "{error}");
        assert!(read_archive_member_exact(&path, name, 8).is_err());
    }
}

#[test]
fn exact_read_requires_the_declared_length_even_with_a_valid_crc() {
    let dir = TempDir::new().unwrap();
    let path = archive(&dir, &["game.rom"]);
    let mut bytes = fs::read(&path).unwrap();
    let size = directory_start(&bytes) + 24;
    for declared in [7u32, 9] {
        bytes[size..size + 4].copy_from_slice(&declared.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        assert!(read_archive_member_exact(&path, "game.rom", declared.into()).is_err());
    }
}
