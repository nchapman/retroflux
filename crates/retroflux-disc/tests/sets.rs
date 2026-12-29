use retroflux_disc::{Cue, CueSheet, Playlist, Position, SECTOR_BYTES, fingerprint, identity, msf};
use std::io::{Cursor, Write};

fn bin(bytes: &[u8]) -> std::io::Result<std::fs::File> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    Ok(file)
}

#[test]
fn cue_file_boundaries_stored_and_virtual_gaps() {
    let text = "\u{feff}REM LOOP 20\r\nfile \"game one.bin\" binary\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n\
        TRACK 02 AUDIO\nINDEX 00 00:00:02\nINDEX 01 00:00:03\nINDEX 02 00:00:04\nPOSTGAP 00:00:02\n\
        FILE other.bin MOTOROLA\nTRACK 03 AUDIO\nFLAGS PRE\nPREGAP 00:02:00\nINDEX 01 00:00:00";
    let mut cue = Cue::mount(text, |name| match name {
        "game one.bin" => bin(&[
            vec![7; 4096],
            vec![9; SECTOR_BYTES],
            vec![3; 2 * SECTOR_BYTES],
        ]
        .concat()),
        "other.bin" => bin(&[5; SECTOR_BYTES]),
        _ => panic!("unexpected file"),
    })
    .unwrap();
    assert_eq!(cue.sectors, [2, 2, 1]);
    assert_eq!(cue.sheet.remarks, ["LOOP 20"]);
    assert_eq!(cue.sheet.tracks[1].indexes, [(2, 4)]);
    assert_eq!(cue.sheet.tracks[1].postgap.frames, 2);
    assert_eq!(cue.sheet.tracks[2].pregap.frames, 150);
    assert_eq!(cue.sheet.tracks[2].flags, ["PRE"]);
    let mut raw = [0; SECTOR_BYTES];
    for (track, relative, byte) in [(1, 0, 3), (1, -1, 9), (2, 0, 5), (1, 1, 3)] {
        cue.read_sector(track, relative, &mut raw).unwrap();
        assert_eq!(raw, [byte; SECTOR_BYTES]);
    }
    cue.read_sector(0, 1, &mut raw[..2048]).unwrap();
    assert_eq!(raw[0], 7);
    for (track, relative) in [(0, 0), (1, -2), (1, 2), (2, -1), (3, 0)] {
        assert!(cue.read_sector(track, relative, &mut raw).is_err());
    }
}

#[test]
fn cue_rejects_missing_misplaced_or_impossible_indexes() {
    const START: &str = "FILE game.bin BINARY\nTRACK 01 AUDIO\n";
    for tail in [
        "",
        "INDEX 00 00:00:00",
        "INDEX 01 00:60:00",
        "INDEX 01 00:00:75",
        "INDEX 01 4294967295:00:00",
        "INDEX 01 00:00:00\nINDEX 01 00:00:01",
        "PREGAP 00:00:01\nINDEX 00 00:00:00\nINDEX 01 00:00:01",
        "INDEX 01 00:00:01\nTRACK 02 AUDIO\nINDEX 01 00:00:01",
        "INDEX 01 00:00:01\nFILE other.bin BINARY",
        "INDEX 01 00:00:00\nTRACK 03 AUDIO\nINDEX 01 00:00:01",
    ] {
        assert!(
            CueSheet::parse(&format!("{START}{tail}")).is_err(),
            "{tail}"
        );
    }
    let text = format!("{START}INDEX 01 00:00:01");
    for size in [0, SECTOR_BYTES, SECTOR_BYTES * 2 - 1] {
        assert!(Cue::mount(&text, |_| bin(&vec![0; size])).is_err());
    }
}

#[test]
fn wave_scans_only_bounded_chunks_and_skips_odd_padding() {
    let sheet = "FILE track.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00";
    let mut wave = b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0a\0data".to_vec();
    wave.extend((SECTOR_BYTES as u32).to_le_bytes());
    wave.extend([13; SECTOR_BYTES]);
    let mut cue = Cue::mount(sheet, |_| bin(&wave)).unwrap();
    let mut raw = [0; SECTOR_BYTES];
    cue.read_sector(0, 0, &mut raw).unwrap();
    assert_eq!(raw, [13; SECTOR_BYTES]);
    wave.pop();
    assert!(Cue::mount(sheet, |_| bin(&wave)).is_err());
    // Valid samples after too many empty chunks must be rejected without
    // walking an arbitrary RIFF file or allocating a large fixture.
    let mut excess = wave[..12].to_vec();
    excess.extend(b"JUNK\0\0\0\0".repeat(1000));
    excess.extend(&wave[22..]);
    excess.push(13);
    assert!(Cue::mount(sheet, |_| bin(&excess)).is_err());
}

#[test]
fn m3u_limits_and_nonrecursive_local_paths() {
    for name in [
        "",
        "# comment",
        "#\0",
        "a.m3U",
        "b.m3u8",
        "../out.bin",
        "sub/../file.bin",
        "//bin",
        "x\\y",
        "file://a",
        "a\nb\nc",
        "dir//x",
    ] {
        assert!(Playlist::parse(name, 2).is_err(), "{name}");
    }
    assert!(Playlist::parse(&"#".repeat(128 * 1024 + 1), 8).is_err());
    assert_eq!(
        Playlist::parse("\u{feff}#EXTM3U\r\n\n /sub/one.cue\ntwo.CHD", 2)
            .unwrap()
            .entries,
        ["sub/one.cue", "two.CHD"]
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn descriptor_relative_lookups_are_confined_and_keep_handles() -> std::io::Result<()> {
    use retroflux_disc::RelativeFile;
    use std::fs::{self, File};
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let list = path.join("set.m3u");
    let game = path.join("disc");
    fs::create_dir(&game)?;
    fs::write(&list, "/disc/one.cue\nnext.bin")?;
    fs::write(
        game.join("one.cue"),
        "FILE disc.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00",
    )?;
    fs::write(game.join("disc.bin"), [45; SECTOR_BYTES])?;
    fs::write(path.join("next.bin"), [73; SECTOR_BYTES])?;
    let open = || RelativeFile::from_file(File::open(&list)?);
    let mut set = Playlist::open(open()?, 2)?;
    assert_eq!(set.len(), 2);
    fs::rename(&game, path.join("moved"))?;
    let mut disc = Cue::open(set.remove(0))?;
    fs::remove_file(path.join("moved/disc.bin"))?;
    let mut out = [0; SECTOR_BYTES];
    disc.read_sector(0, 0, &mut out)?;
    assert_eq!(out[0], 45);
    symlink(path.join("moved"), &game)?;
    symlink(path.join("next.bin"), path.join("link"))?;
    fs::hard_link(path.join("next.bin"), path.join("hard"))?;
    for entry in [
        "disc/one.cue",
        "link",
        "hard",
        "next.bin",
        "moved",
        "absent",
    ] {
        assert!(open()?.relative(entry).is_err(), "{entry}");
    }
    assert!(Playlist::open(open()?, 2).is_err());
    assert!(RelativeFile::verify(File::open(&list)?, &path.join("moved/one.cue")).is_err());
    Ok(())
}

#[test]
fn position_wire_format_countdown_crc_and_interleave() {
    let p = Position::at(1, true, 150, 150);
    let q = [0x41, 1, 1, 0, 0, 0, 0, 0, 2, 0, 0x28, 0x32];
    assert_eq!(p.q(), q);
    for (byte, group) in q.into_iter().zip(p.interleaved().as_chunks::<8>().0) {
        assert_eq!(byte, group.iter().fold(0, |v, bit| (v << 1) | (bit >> 6)));
    }
    let lead = Position::at(19, false, 5000, 4924);
    assert_eq!(&lead.q()[..6], &[1, 0x19, 0, 0, 1, 1]);
    assert_eq!(msf(75 * 60 * 120 + 74), [0xc0, 0, 0x74]);
}

#[test]
fn identity_preserves_length_sample_spacing_and_tail() {
    let window = 65536;
    let mut data = vec![0; window * 65 + 31];
    let mut expected = blake3::Hasher::new();
    expected.update(&(data.len() as u64).to_le_bytes());
    let span = data.len() - window;
    for i in 0..64 {
        let start = if i == 63 { span } else { i * (span / 63) };
        data[start..start + window].fill(i as u8);
        expected.update(&data[start..start + window]);
    }
    let mut source = Cursor::new(&data);
    let id = identity(&mut source).unwrap();
    assert_eq!(&id, expected.finalize().as_bytes());
    assert_eq!(source.position(), 0);
    data[window] += 1;
    assert_eq!(identity(&mut Cursor::new(&data)).unwrap(), id);
    *data.last_mut().unwrap() = 42;
    assert_ne!(identity(&mut Cursor::new(&data)).unwrap(), id);
    let mut small = Cursor::new(b"abc");
    assert_eq!(
        identity(&mut small).unwrap(),
        *blake3::hash(b"\x03\0\0\0\0\0\0\0abc").as_bytes()
    );
    for (size, samples) in [(2, 2), (4, 2), (3, 1), (3, 65)] {
        assert!(fingerprint(&mut small, size, samples).is_err());
    }
}
