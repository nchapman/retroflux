use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use retroflux_recording::{ControllerLayout, Frame, Recording, Replay};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn sample(step: usize) -> Frame {
    let mut frame = Frame::default();
    frame.0[30..34].copy_from_slice(&(step as u32).to_le_bytes());
    frame.0[37..39].copy_from_slice(&i16::MIN.to_le_bytes());
    frame
}

fn create(path: &Path, count: usize) -> Result {
    let mut writer = Recording::create(path, [42; 32])?;
    for step in 0..count {
        writer.push(sample(step))?;
    }
    writer.publish(count, |tmp| {
        let replay = Replay::open(tmp)?;
        assert_eq!(replay.frames(), count as u64);
        Ok(())
    })
}

#[test]
fn encoding_is_repeatable_and_identity_survives_conversion_at_block_boundaries() -> Result {
    for count in [1, 4095, 4096, 4097, 8192] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("new.rfr");
        let legacy = dir.path().join("old.rfm");
        let other = dir.path().join("extensionless");
        for file in [&path, &legacy, &other] {
            create(file, count)?;
        }
        let bytes = fs::read(path)?;
        assert_eq!(&bytes[..8], b"RFXRECD\x01");
        assert_eq!(bytes, fs::read(&other)?);
        assert_eq!(bytes[40], 1);
        let mut replay = Replay::open(&other)?;
        assert_eq!(replay.encoding(), "zstd");
        let old = Replay::open(&legacy)?;
        assert_eq!(old.encoding(), "raw");
        assert_eq!(replay.checksum(), old.checksum());
        assert_eq!(replay.content(), [42; 32]);
        for step in 0..count {
            assert_eq!(replay.read_frame()?, sample(step).0);
        }
        assert_eq!(
            replay.read_frame().unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }
    Ok(())
}

#[test]
fn rejects_invalid_lengths_versions_counts_corruption_and_unconsumed_data_before_replay() -> Result
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("input.rfr");
    create(&path, 4097)?;
    let good = fs::read(&path)?;
    let footer = good.len() - 40;
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert!(Replay::open(&path).is_err());
    };
    for offset in [0, 7, 8, 40, 45, footer - 1, footer + 8] {
        let mut bad = good.clone();
        bad[offset] ^= 0xff;
        reject(&bad);
    }
    for length in [0, 8, 41, 45, footer, good.len() - 1] {
        reject(&good[..length]);
    }
    for count in [0, 1, 4096, 4098, 16_777_217, u64::MAX] {
        let mut bad = good.clone();
        bad[footer..footer + 8].copy_from_slice(&count.to_le_bytes());
        reject(&bad);
    }
    for length in [0, 1, 192 * 1024 + 1, u32::MAX] {
        let mut bad = good.clone();
        bad[41..45].copy_from_slice(&length.to_le_bytes());
        reject(&bad);
    }
    let mut bad = good.clone();
    bad.insert(footer, 0);
    reject(&bad);
    // A second empty Zstd frame must not be silently consumed in one block.
    let n = u32::from_le_bytes(good[41..45].try_into()?);
    let extra = zstd::bulk::compress(&[], 3)?;
    let mut joined = good;
    joined[41..45].copy_from_slice(&(n + extra.len() as u32).to_le_bytes());
    joined.splice(45 + n as usize..45 + n as usize, extra);
    reject(&joined);
    Ok(())
}

#[test]
fn inconsistent_step_count_cannot_publish() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bad.rfr");
    let mut writer = Recording::create(&path, [0; 32])?;
    writer.push(Frame::default())?;
    assert!(writer.publish(2, |_| Ok(())).is_err());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn single_pad_is_part_of_verified_input_identity() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pinned.rfr");
    let legacy = dir.path().join("legacy.rfm");
    assert!(Recording::create_with_controllers(&legacy, [42; 32], true).is_err());
    create(&legacy, 1)?;
    let defaults = Replay::open(&legacy)?;
    assert!(!defaults.single_pad());
    let mut writer = Recording::create_with_controllers(&path, [42; 32], true)?;
    writer.push(sample(0))?;
    writer.publish(1, |_| Ok(()))?;
    let mut replay = Replay::open(&path)?;
    assert!(replay.single_pad());
    assert_ne!(replay.checksum(), defaults.checksum());
    assert_eq!(replay.read_frame()?, sample(0).0);
    let mut bytes = fs::read(&path)?;
    assert_eq!(&bytes[..8], b"RFXRECD\x02");
    assert_eq!(bytes[41], 1);
    bytes[41] = 0;
    fs::write(&path, &bytes)?;
    assert!(Replay::open(&path).is_err());
    // Stripping the controller field and reverting the version cannot pass verification.
    bytes.remove(41);
    bytes[7] = 1;
    fs::write(&path, bytes)?;
    assert!(Replay::open(&path).is_err());
    Ok(())
}

fn record_layout(path: &Path, single_pad: bool, layout: &ControllerLayout) -> Result {
    let mut writer = Recording::create_with_layout(path, [42; 32], single_pad, layout)?;
    writer.push(sample(0))?;
    writer.publish(1, |_| Ok(()))
}

#[test]
fn empty_layout_preserves_v1_and_v2_headers_payloads_and_pins() -> Result {
    let dir = tempfile::tempdir()?;
    let legacy = dir.path().join("legacy.rfm");
    let empty = ControllerLayout::default();
    record_layout(&legacy, false, &empty)?;
    let raw = fs::read(&legacy)?;
    Replay::open(&legacy)?.check_layout(false, &empty)?;
    for single_pad in [false, true] {
        let path = dir.path().join(format!("{single_pad}.rfr"));
        record_layout(&path, single_pad, &empty)?;
        let replay = Replay::open(&path)?;
        assert_eq!(replay.layout(), &empty);
        replay.check_layout(single_pad, &empty)?;
        let version = if single_pad { 2 } else { 1 };
        let mut logical = b"RFXINPT".to_vec();
        logical.push(version);
        logical.extend_from_slice(&[42; 32]);
        if single_pad {
            logical.push(1);
        }
        logical.extend_from_slice(&sample(0).0);
        assert_eq!(&replay.checksum(), blake3::hash(&logical).as_bytes());
        if !single_pad {
            assert_eq!(&raw[..80], logical);
        }
        let mut expected = b"RFXRECD".to_vec();
        expected.push(version);
        expected.extend_from_slice(&[42; 32]);
        expected.push(1);
        if single_pad {
            expected.push(1);
        }
        let payload = zstd::bulk::compress(&sample(0).0, 3)?;
        expected.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        expected.extend_from_slice(&payload);
        expected.extend_from_slice(&1u64.to_le_bytes());
        expected.extend_from_slice(&replay.checksum());
        assert_eq!(fs::read(path)?, expected);
    }
    Ok(())
}

#[test]
fn v3_canonicalizes_per_side_ports_and_verifies_the_entire_layout() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("explicit.rfr");
    let other = dir.path().join("sorted.rfr");
    let layout = ControllerLayout {
        reference: vec![(3, 0x87654321), (0, 0)],
        candidate: vec![(0, u32::MAX)],
    };
    record_layout(&path, false, &layout)?;
    let mut replay = Replay::open(&path)?;
    assert_eq!(replay.encoding(), "zstd");
    assert!(!replay.single_pad());
    assert_eq!(replay.layout().reference, [(0, 0), (3, 0x87654321)]);
    assert_eq!(replay.layout().candidate, layout.candidate);
    assert_eq!(replay.read_frame()?, sample(0).0);
    replay.check_layout(false, &layout)?;
    assert!(replay.check_layout(true, &layout).is_err());
    assert!(replay.check_controllers(false).is_err());
    assert!(replay.check_controllers(true).is_err());
    record_layout(&other, false, replay.layout())?;
    let good = fs::read(&path)?;
    assert_eq!(good, fs::read(other)?);
    assert_eq!(&good[..8], b"RFXRECD\x03");
    let config = [9, 0, 0, 0, 0, 0x21, 0x43, 0x65, 0x87, 1, 255, 255, 255, 255];
    assert_eq!(&good[41..55], config);
    let mut hash = blake3::Hasher::new();
    hash.update(b"RFXINPT\x03")
        .update(&[42; 32])
        .update(&config)
        .update(&sample(0).0);
    assert_eq!(hash.finalize().as_bytes(), &replay.checksum());
    for (offset, value) in [(41, 10), (42, 1), (50, 2), (54, 0)] {
        let mut bad = good.clone();
        bad[offset] = value;
        fs::write(&path, bad)?;
        assert_eq!(
            Replay::open(&path).err().unwrap().to_string(),
            "input recording checksum mismatch"
        );
    }
    for config in [&[0, 0][..], &[16, 0], &[0, 16]] {
        let mut bad = good.clone();
        bad.splice(41..55, config.iter().copied());
        fs::write(&path, bad)?;
        assert!(Replay::open(&path).is_err());
    }
    Ok(())
}

#[test]
fn one_sided_disconnects_are_distinct_and_invalid_overrides_fail_closed() -> Result {
    let dir = tempfile::tempdir()?;
    let reference = ControllerLayout {
        reference: vec![(0, 0)],
        candidate: vec![],
    };
    let candidate = ControllerLayout {
        reference: vec![],
        candidate: vec![(0, 0)],
    };
    let path = dir.path().join("ref.rfr");
    let other = dir.path().join("candidate.rfr");
    record_layout(&path, false, &reference)?;
    record_layout(&other, false, &candidate)?;
    let replay = Replay::open(&path)?;
    let second = Replay::open(&other)?;
    assert_eq!(replay.layout(), &reference);
    assert_eq!(second.layout(), &candidate);
    assert_ne!(replay.checksum(), second.checksum());
    assert!(replay.check_layout(false, &candidate).is_err());
    let bad = dir.path().join("bad.rfr");
    assert!(record_layout(&bad, true, &reference).is_err());
    assert!(record_layout(&bad.with_extension("RFM"), false, &candidate).is_err());
    for layout in [
        ControllerLayout {
            reference: vec![(0, 0), (0, 1)],
            candidate: vec![],
        },
        ControllerLayout {
            reference: vec![],
            candidate: vec![(4, 1)],
        },
    ] {
        assert!(record_layout(&bad, false, &layout).is_err());
        assert!(replay.check_layout(false, &layout).is_err());
    }
    Ok(())
}
