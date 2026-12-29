use retroflux_disc::{Chd, FRAME_BYTES, SECTOR_BYTES};
use std::io::{self, Cursor, Read, Seek, SeekFrom};

const HUNK: usize = FRAME_BYTES * 4;
const META: usize = 2048;

fn put<const N: usize>(dst: &mut [u8], offset: usize, data: [u8; N]) {
    dst[offset..offset + N].copy_from_slice(&data);
}

fn record(bytes: &mut [u8], at: usize, tag: [u8; 4], text: &str, next: u64) {
    put(bytes, at, tag);
    put(
        bytes,
        at + 4,
        (0x01000001 + text.len() as u32).to_be_bytes(),
    );
    put(bytes, at + 8, next.to_be_bytes());
    bytes[at + 16..at + 16 + text.len()].copy_from_slice(text.as_bytes());
}

fn image(hunks: usize) -> Vec<u8> {
    let mut bytes = vec![0; (1 + hunks) * HUNK];
    put(&mut bytes, 0, *b"MComprHD");
    put(&mut bytes, 8, 124u32.to_be_bytes());
    put(&mut bytes, 12, 5u32.to_be_bytes());
    put(&mut bytes, 32, ((hunks * HUNK) as u64).to_be_bytes());
    put(&mut bytes, 40, 124u64.to_be_bytes());
    put(&mut bytes, 48, (META as u64).to_be_bytes());
    put(&mut bytes, 56, (HUNK as u32).to_be_bytes());
    put(&mut bytes, 60, (FRAME_BYTES as u32).to_be_bytes());
    record(
        &mut bytes,
        META,
        *b"CHTR",
        &format!("TRACK:1 TYPE:MODE1 SUBTYPE:NONE FRAMES:{}", hunks * 4),
        0,
    );
    for i in 0..hunks {
        put(&mut bytes, 124 + i * 4, (i as u32 + 1).to_be_bytes());
    }
    for (i, sector) in bytes[HUNK..]
        .as_chunks_mut::<FRAME_BYTES>()
        .0
        .iter_mut()
        .enumerate()
    {
        sector.fill((i + 1) as u8);
    }
    bytes
}

fn legacy(version: u32, hunks: usize) -> Vec<u8> {
    let mut bytes = image(hunks);
    bytes[8..META].fill(0);
    let start = if version == 3 { 120 } else { 108 };
    put(&mut bytes, 8, (start as u32).to_be_bytes());
    put(&mut bytes, 12, version.to_be_bytes());
    put(&mut bytes, 20, 1u32.to_be_bytes());
    put(&mut bytes, 24, (hunks as u32).to_be_bytes());
    put(&mut bytes, 28, ((hunks * HUNK) as u64).to_be_bytes());
    put(&mut bytes, 36, (META as u64).to_be_bytes());
    put(
        &mut bytes,
        if version == 3 { 76 } else { 44 },
        (HUNK as u32).to_be_bytes(),
    );
    let crc = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC).checksum(&bytes[HUNK..2 * HUNK]);
    for i in 0..hunks {
        let base = start + 16 * i;
        put(&mut bytes, base + 8, crc.to_be_bytes());
        if i == 0 {
            put(&mut bytes, base, (HUNK as u64).to_be_bytes());
            put(&mut bytes, base + 12, (HUNK as u16).to_be_bytes());
            bytes[base + 15] = 2;
        } else {
            put(&mut bytes, base, ((i - 1) as u64).to_be_bytes());
            bytes[base + 15] = 4;
        }
    }
    put(&mut bytes, start + 16 * hunks, *b"EndOfListCookie\0");
    bytes
}

// Two map entries with a fixed-width Huffman tree. CD-Zlib data from
// Python zlib.compress(bytes([value])*size,9)[2:-4], for 4 sectors and 4
// subcodes respectively. The second entry is a self-reference.
fn compressed(target: u8, bad_crc: bool) -> Vec<u8> {
    let mut bytes = image(2);
    bytes.truncate(HUNK);
    bytes[124..META].fill(0);
    let payload = [
        0, 0, 27, 237, 193, 49, 1, 0, 0, 0, 194, 160, 62, 235, 31, 208, 24, 62, 64, 1, 0, 0, 0, 0,
        0, 0, 0, 0, 124, 12, 19, 20, 28, 5, 3, 9, 0,
    ];
    bytes.extend(payload);
    let mut decoded = [17; HUNK];
    for frame in decoded.as_chunks_mut::<FRAME_BYTES>().0 {
        frame[..SECTOR_BYTES].fill(42);
    }
    let crc16 = crc::Crc::<u16>::new(&crc::CRC_16_IBM_3740);
    let crc = crc16.checksum(&decoded) ^ u16::from(bad_crc);
    let mut expanded = [0; 24];
    expanded[3] = payload.len() as u8;
    put(&mut expanded, 8, (HUNK as u16).to_be_bytes());
    put(&mut expanded, 10, crc.to_be_bytes());
    expanded[12] = 5;
    expanded[21] = target;
    put(&mut bytes, 16, *b"cdzl");
    put(&mut bytes, 124, 13u32.to_be_bytes());
    put(&mut bytes, 132, (HUNK as u16).to_be_bytes());
    put(&mut bytes, 134, crc16.checksum(&expanded).to_be_bytes());
    put(&mut bytes, 136, [8, 8, 0, 0]);
    put(&mut bytes, 140, [0x44; 8]);
    put(&mut bytes, 148, [5, payload.len() as u8]);
    put(&mut bytes, 150, crc.to_be_bytes());
    bytes[152] = target;
    bytes
}

#[test]
fn cd_codec_integrity_and_v5_aliases() {
    let mut disc = Chd::from_reader(Cursor::new(compressed(0, false))).unwrap();
    for frame in [6, 0, 3, 4] {
        let bytes = disc.frame(frame).unwrap();
        assert_eq!(&bytes[..SECTOR_BYTES], &[42; SECTOR_BYTES]);
        assert_eq!(&bytes[SECTOR_BYTES..], &[17; 96]);
    }
    for target in [1, 2, 255] {
        assert!(Chd::from_reader(Cursor::new(compressed(target, false))).is_err());
    }
    let mut bytes = compressed(0, false);
    bytes[135] ^= 1;
    assert!(Chd::from_reader(Cursor::new(bytes)).is_err());
    let mut disc = Chd::from_reader(Cursor::new(compressed(0, true))).unwrap();
    let error = disc.frame(4).unwrap_err().to_string();
    assert!(
        error.contains("CHD hunk 1 (resolved to 0): CRC-16 mismatch"),
        "{error}"
    );
}

fn tiny_hunks(count: usize) -> Vec<u8> {
    // Python zlib.compress(bytes([42]) * HUNK)[2:-4].
    let payload = [
        237, 193, 129, 0, 0, 0, 0, 195, 32, 159, 249, 3, 30, 228, 85, 1, 0, 0, 0, 0, 0, 0, 0, 0,
        240, 104,
    ];
    let mut bytes = legacy(4, count);
    let crc = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC).checksum(&[42; HUNK]);
    for i in 0..count {
        let base = 108 + i * 16;
        let offset = HUNK + i * payload.len();
        put(&mut bytes, offset, payload);
        put(&mut bytes, base, (offset as u64).to_be_bytes());
        put(&mut bytes, base + 8, crc.to_be_bytes());
        put(&mut bytes, base + 12, (payload.len() as u16).to_be_bytes());
        bytes[base + 15] = 1;
    }
    bytes.truncate(HUNK + count * payload.len());
    bytes
}

struct Capped {
    bytes: Cursor<Vec<u8>>,
    limit: usize,
    interrupt: bool,
}

impl Seek for Capped {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.bytes.seek(to)
    }
}

impl Read for Capped {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.interrupt {
            self.interrupt = false;
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.interrupt = self.bytes.position() >= HUNK as u64;
        let n = out.len().min(self.limit);
        self.bytes.read(&mut out[..n])
    }
}

fn capped(bytes: Vec<u8>, limit: usize, depth: u32) -> Chd<Capped> {
    let mut disc = Chd::from_reader(Capped {
        bytes: Cursor::new(bytes),
        limit,
        interrupt: false,
    })
    .unwrap();
    disc.read_ahead(depth).unwrap();
    disc
}

#[test]
fn raw_payloads_accept_short_and_interrupted_reads() {
    for depth in [0, 2] {
        for limit in [1, 3000] {
            let mut disc = capped(image(4), limit, depth);
            for frame in [0, 5, 9, 15, 2] {
                assert_eq!(disc.frame(frame).unwrap(), &[frame as u8 + 1; FRAME_BYTES]);
            }
        }
    }
}

#[test]
fn compressed_payloads_accept_short_and_interrupted_reads() {
    for depth in [0, 2] {
        let mut disc = capped(tiny_hunks(4), 7, depth);
        for frame in [0, 5, 9, 15, 2] {
            assert_eq!(disc.frame(frame).unwrap(), &[42; FRAME_BYTES]);
        }
        let mut disc = capped(compressed(0, false), 1, depth);
        for frame in [0, 4, 3] {
            let bytes = disc.frame(frame).unwrap();
            assert_eq!(&bytes[..SECTOR_BYTES], &[42; SECTOR_BYTES]);
            assert_eq!(&bytes[SECTOR_BYTES..], &[17; 96]);
        }
    }
}

#[test]
fn sequential_tiny_hunks_share_reads_without_splitting_a_payload() {
    use std::cell::Cell;
    struct Count<'a>(Cursor<Vec<u8>>, &'a Cell<usize>);
    impl Seek for Count<'_> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    impl Read for Count<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.1.set(self.1.get() + 1);
            self.0.read(out)
        }
    }
    let reads = Cell::new(0);
    let mut disc = Chd::from_reader(Count(Cursor::new(tiny_hunks(100)), &reads)).unwrap();
    reads.set(0);
    for i in (0..100).chain([2, 99]) {
        assert_eq!(disc.frame(i * 4).unwrap(), &[42; FRAME_BYTES]);
    }
    assert!(reads.get() < 10, "{} payload reads", reads.get());
}

#[test]
fn raw_hunk_after_a_tiny_payload_starts_inside_the_read_buffer() {
    let mut bytes = tiny_hunks(2);
    let second = 108 + 16;
    let offset = u64::from_be_bytes(bytes[second..second + 8].try_into().unwrap());
    let raw = &image(1)[HUNK..];
    bytes.truncate(offset as usize);
    bytes.extend_from_slice(raw);
    let crc = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC).checksum(raw);
    put(&mut bytes, second + 8, crc.to_be_bytes());
    put(&mut bytes, second + 12, (HUNK as u16).to_be_bytes());
    bytes[second + 15] = 2;
    let mut disc = Chd::from_reader(Cursor::new(bytes)).unwrap();
    assert_eq!(disc.frame(0).unwrap(), &[42; FRAME_BYTES]);
    assert_eq!(disc.frame(4).unwrap(), &[1; FRAME_BYTES]);
}

#[test]
fn failed_lookahead_does_not_hide_the_good_hunks_around_a_bad_sector() {
    struct BadSector(Cursor<Vec<u8>>, u64);
    impl Seek for BadSector {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }
    impl Read for BadSector {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let start = self.0.position();
            // The first speculative read succeeds only partially, then a
            // refill reaches the bad sector just past the first payload.
            if start != HUNK as u64 && (start..start + out.len() as u64).contains(&self.1) {
                return Err(io::Error::other("untrusted reader path"));
            }
            // Even the exact-range retry can require several reads.
            let n = out.len().min(7);
            self.0.read(&mut out[..n])
        }
    }
    for depth in [0, 2] {
        let mut bytes = tiny_hunks(4);
        // A CRC failure following the bad sector must retain its own diagnostic.
        bytes[108 + 3 * 16 + 8] ^= 1;
        let second = u64::from_be_bytes(bytes[124..132].try_into().unwrap());
        let mut disc = Chd::from_reader(BadSector(Cursor::new(bytes), second)).unwrap();
        disc.read_ahead(depth).unwrap();
        assert_eq!(disc.frame(0).unwrap(), &[42; FRAME_BYTES]);
        // Skip the failed speculative hunk before demanding it explicitly.
        assert_eq!(disc.frame(8).unwrap(), &[42; FRAME_BYTES]);
        let crc = disc.frame(12).unwrap_err();
        assert_eq!(crc.kind(), io::ErrorKind::InvalidData);
        assert!(crc.to_string().contains("CRC-32 mismatch"), "{crc}");
        assert_eq!(disc.frame(0).unwrap(), &[42; FRAME_BYTES]);
        let error = disc.frame(4).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        let message = error.to_string();
        assert!(
            message.contains("CHD hunk 1 (resolved to 1): I/O"),
            "{message}"
        );
        assert!(!message.contains("untrusted"));
        assert_eq!(disc.fills(), 3);
        assert_eq!(disc.frame(8).unwrap(), &[42; FRAME_BYTES]);
        assert_eq!(disc.frame(0).unwrap(), &[42; FRAME_BYTES]);
    }
}

#[test]
fn repeated_zlib_payloads_still_check_each_physical_hunk() {
    let mut bytes = tiny_hunks(3);
    bytes[108 + 16 + 8] ^= 1;
    put(&mut bytes, 108 + 32, 1u64.to_be_bytes());
    bytes[108 + 32 + 15] = 4;
    let mut disc = Chd::from_reader(Cursor::new(bytes)).unwrap();
    for frame in 0..4 {
        assert_eq!(disc.frame(frame).unwrap(), &[42; FRAME_BYTES]);
    }
    assert_eq!(disc.fills(), 1);
    // The second hunk and its alias must both fail.
    for frame in [4, 8] {
        let error = disc.frame(frame).unwrap_err().to_string();
        let context = format!("CHD hunk {} (resolved to 1): CRC-32 mismatch", frame / 4);
        assert!(error.contains(&context), "{error}");
    }
    assert_eq!(disc.fills(), 1);
}

#[test]
fn bad_compressed_payload_reports_a_codec_failure_not_a_checksum_failure() {
    let mut bytes = tiny_hunks(2);
    bytes[HUNK] = 0xff; // Reserved DEFLATE block type.
    let mut disc = Chd::from_reader(Cursor::new(bytes)).unwrap();
    disc.read_ahead(1).unwrap();
    let error = disc.frame(0).unwrap_err().to_string();
    assert!(
        error.contains("CHD hunk 0 (resolved to 0): codec: decompression error"),
        "{error}"
    );
    assert_eq!(disc.frame(4).unwrap(), &[42; FRAME_BYTES]);
}

#[test]
fn legacy_hunks_are_resolved_iteratively_and_checksummed() {
    for version in [3, 4] {
        let mut bytes = legacy(version, 65);
        let mut disc = Chd::from_reader(Cursor::new(&bytes)).unwrap();
        assert_eq!(disc.header().version, version);
        assert_eq!(disc.frame(257).unwrap()[0], 2);
        drop(disc);
        bytes[HUNK] ^= 1;
        let mut disc = Chd::from_reader(Cursor::new(bytes)).unwrap();
        assert!(disc.frame(9).is_err());
        assert!(Chd::from_reader(Cursor::new(legacy(version, 66))).is_err());
    }
    for target in [1, 2, 3, u64::MAX] {
        let mut bytes = legacy(4, 3);
        put(&mut bytes, 108 + 16, target.to_be_bytes());
        assert!(Chd::from_reader(Cursor::new(bytes)).is_err());
    }
}

#[test]
fn gd_padding_and_both_kinds_of_gaps_report_storage_not_time() {
    let mut bytes = image(4);
    bytes[META..HUNK].fill(0);
    record(
        &mut bytes,
        META,
        *b"CHGD",
        "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:5 PAD:2 PREGAP:150 PGTYPE:MODE1 PGSUB:NONE POSTGAP:2",
        2400,
    );
    record(
        &mut bytes,
        2400,
        *b"CHGT",
        "TRACK:2 TYPE:AUDIO SUBTYPE:RW FRAMES:4 PREGAP:1 PGTYPE:VAUDIO PGSUB:RW POSTGAP:0",
        2600,
    );
    record(
        &mut bytes,
        2600,
        *b"CHT2",
        "TRACK:3 TYPE:MODE2_RAW FRAMES:4",
        0,
    );
    let mut disc = Chd::from_reader(Cursor::new(bytes)).unwrap();
    let tracks = disc.tracks();
    assert_eq!(tracks[0].pregap.frames, 150);
    assert!(!tracks[0].pregap.stored);
    assert_eq!(tracks[0].postgap.frames, 2);
    assert_eq!(tracks[0].sectors(), 3);
    assert_eq!(tracks[1].offset, 8);
    assert_eq!(tracks[1].data_start(), 9);
    assert_eq!(tracks[1].sectors(), 3);
    assert_eq!(tracks[2].data_start(), 12);
    let data = tracks[1].data_start();
    assert_eq!(disc.frame(data).unwrap()[0], 10);
}

#[test]
fn reject_unbounded_geometry_corrupt_metadata_and_truncation() {
    let bytes = image(3);
    for len in [0, 8, 123, 124, 130, META + 10, bytes.len() - 1] {
        assert!(Chd::from_reader(Cursor::new(&bytes[..len])).is_err());
    }
    for pos in [
        0,
        8,
        12,
        32,
        40,
        48,
        56,
        60,
        104,
        124,
        META,
        META + 5,
        META + 8,
    ] {
        let mut bad = bytes.clone();
        bad[pos] = 255;
        assert!(Chd::from_reader(Cursor::new(bad)).is_err(), "offset {pos}");
    }
    for version in [3, 4, 5] {
        let mut bad = if version == 5 {
            image(1)
        } else {
            legacy(version, 1)
        };
        put(&mut bad, META + 8, (META as u64).to_be_bytes());
        assert!(Chd::from_reader(Cursor::new(bad)).is_err());
    }
    for pos in [124, 136, 137, 138] {
        let mut bad = compressed(0, false);
        bad[pos] = 255;
        assert!(Chd::from_reader(Cursor::new(bad)).is_err());
    }
    for fields in [
        "FRAMES:0",
        "FRAMES:5",
        "FRAMES:4 PAD:4",
        "FRAMES:4 PREGAP:5 PGTYPE:VAUDIO",
        "FRAMES:3 FRAMES:4",
        "FRAMES:4294967295",
    ] {
        let mut bad = image(1);
        record(
            &mut bad,
            META,
            *b"CHTR",
            &format!("TRACK:1 TYPE:AUDIO {fields}\0"),
            0,
        );
        assert!(Chd::from_reader(Cursor::new(bad)).is_err(), "{fields}");
    }
}

struct Damaged(Cursor<Vec<u8>>);
impl Seek for Damaged {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}
impl Read for Damaged {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.0.position() as usize / HUNK {
            2 => panic!("decoder fault"),
            3 if self.0.position() == (3 * HUNK) as u64 => {
                let n = out.len().min(17);
                self.0.read(&mut out[..n])
            }
            3 => Ok(0), // Premature EOF after a partial payload.
            _ => self.0.read(out),
        }
    }
}

#[test]
fn prefetch_rest_and_seeks_do_not_publish_partial_or_failed_hunks() {
    for depth in [0, 1, 8] {
        let mut bytes = image(14);
        put(&mut bytes, 124 + 4 * 5, [0; 4]);
        let mut disc = Chd::from_reader(Damaged(Cursor::new(bytes))).unwrap();
        disc.read_ahead(depth).unwrap();
        for frame in [0, 1, 17, 4, 3, 8, 10, 20, 55, 12, 17, 18, 0, 4, 12, 39] {
            if frame % 3 == 0 {
                disc.rest().unwrap();
            }
            if frame % 2 == 0 {
                disc.resume().unwrap();
            }
            let sector = disc.frame(frame);
            if (4..8).contains(&frame) {
                assert!(sector.is_err());
            } else if (8..12).contains(&frame) {
                let error = sector.unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                assert!(
                    error
                        .to_string()
                        .contains("CHD hunk 2 (resolved to 2): truncated payload"),
                    "{error}"
                );
            } else {
                assert_eq!(
                    sector.unwrap()[0],
                    if frame == 20 { 0 } else { frame as u8 + 1 }
                );
            }
        }
        assert!(disc.frame(56).is_err());
        let fills = disc.fills();
        disc.frame(38).unwrap();
        assert_eq!(disc.fills(), fills);
        disc.rest().unwrap();
        assert!(disc.read_ahead(33).is_err());
    }
}

#[test]
fn speculation_is_bounded_and_rest_preserves_completed_buffers() {
    use std::sync::mpsc;
    use std::thread::{self, ThreadId};
    use std::time::Duration;
    struct Watch {
        bytes: Cursor<Vec<u8>>,
        reads: mpsc::Sender<(usize, ThreadId)>,
    }
    impl Seek for Watch {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.bytes.seek(to)
        }
    }
    impl Read for Watch {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if out.len() == HUNK {
                let index = self.bytes.position() as usize / HUNK - 1;
                self.reads.send((index, thread::current().id())).unwrap();
            }
            self.bytes.read(out)
        }
    }
    let (tx, rx) = mpsc::channel();
    let mut disc = Chd::from_reader(Watch {
        bytes: Cursor::new(image(12)),
        reads: tx,
    })
    .unwrap();
    let caller = thread::current().id();
    let read = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    disc.frame(0).unwrap();
    assert_eq!(read(), (0, caller));
    disc.read_ahead(3).unwrap();
    disc.frame(4).unwrap();
    let (index, decoder) = read();
    assert_eq!(index, 1);
    if decoder == caller {
        // Auto scheduling without a spare CPU must not run speculative work.
        assert!(rx.try_recv().is_err());
        return;
    }
    for expected in 2..=4 {
        assert_eq!(read(), (expected, decoder));
    }
    disc.rest().unwrap();
    for i in 2..=4 {
        disc.frame(4 * i).unwrap();
    }
    assert!(rx.try_recv().is_err());
    disc.resume().unwrap();
    for expected in 5..=7 {
        assert_eq!(read(), (expected, decoder));
    }
    drop(disc);
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
fn malformed_map_tree_cannot_unwind_through_open() {
    let mut bytes = compressed(0, false);
    // An RLE run of 17 symbols is one past the sixteen-code decoder table.
    put(&mut bytes, 140, [0x14, 0xe0]);
    assert!(Chd::from_reader(Cursor::new(bytes)).is_err());
}
