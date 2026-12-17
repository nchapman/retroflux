//! Synthetic one-hour workloads. No game, controller, or private input needed.
use std::time::Instant;

use retroflux_recording::{FRAME_BYTES, Frame, Recording, Replay};

fn workload(hold: usize, players: usize, analog: bool) -> Vec<Frame> {
    let mut seed = 13_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as u16
    };
    let mut frame = Frame::default();
    (0..216_000)
        .map(|step| {
            for pad in frame.0.as_chunks_mut::<10>().0.iter_mut().take(players) {
                if step % hold == 0 {
                    let mask = [0_u16, 1, 16, 32, 64, 128, 129, 65, 256][next() as usize % 9];
                    pad[..2].copy_from_slice(&mask.to_le_bytes());
                }
                if analog {
                    for axis in pad[2..].as_chunks_mut::<2>().0 {
                        let value = u16::from_le_bytes([axis[0], axis[1]])
                            .wrapping_add(next() % 513)
                            .wrapping_sub(256);
                        axis.copy_from_slice(&value.to_le_bytes());
                    }
                }
            }
            frame
        })
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    println!(
        "Bytes (RLE columns exclude container); write includes verification, read includes open and replay"
    );
    println!(
        "{:<15} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "Input", "Raw", "RLE", "RLE+zstd", "RFR", "Write ms", "Read ms"
    );
    for (name, hold, players, analog) in [
        ("auto", 60, 1, false),
        ("digital", 7, 1, false),
        ("multiplayer", 11, 4, false),
        ("analog", 12, 1, true),
        ("4-pad analog", 12, 4, true),
    ] {
        let frames = workload(hold, players, analog);
        let mut rle = 0;
        let mut compressed = 0;
        for block in frames.chunks(4096) {
            let mut data = Vec::new();
            for run in block.chunk_by(|a, b| a == b) {
                data.extend_from_slice(&(run.len() as u16).to_le_bytes());
                data.extend_from_slice(&run[0].0);
            }
            rle += data.len();
            compressed += zstd::bulk::compress(&data, 3)?.len();
        }
        let path = dir.path().join(format!("{name}.rfr"));
        let start = Instant::now();
        let mut output = Recording::create(&path, [0; 32])?;
        for &frame in &frames {
            output.push(frame)?;
        }
        output.publish(frames.len(), |p| {
            Replay::open(p)?;
            Ok(())
        })?;
        let write = start.elapsed();
        let start = Instant::now();
        let mut input = Replay::open(&path)?;
        for frame in &frames {
            assert_eq!(input.read_frame()?, frame.0);
        }
        let read = start.elapsed();
        println!(
            "{name:<15} {:>10} {rle:>10} {compressed:>10} {:>10} {:>10.2} {:>10.2}",
            frames.len() * FRAME_BYTES,
            path.metadata()?.len(),
            write.as_secs_f64() * 1000.,
            read.as_secs_f64() * 1000.
        );
    }
    Ok(())
}
