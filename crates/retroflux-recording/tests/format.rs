use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use retroflux_recording::{Frame, Recording, Replay};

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
        assert_eq!(replay.frames, count as u64);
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
        assert_eq!(replay.checksum, old.checksum);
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
    assert!(!defaults.single_pad);
    let mut writer = Recording::create_with_controllers(&path, [42; 32], true)?;
    writer.push(sample(0))?;
    writer.publish(1, |_| Ok(()))?;
    let mut replay = Replay::open(&path)?;
    assert!(replay.single_pad);
    assert_ne!(replay.checksum, defaults.checksum);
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
