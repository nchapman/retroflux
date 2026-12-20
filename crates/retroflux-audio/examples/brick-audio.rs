//! Silent Brick startup comparison. No window, input, game or card required.
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, StreamConfig};
use retroflux_audio::Output;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const STEREO: StreamConfig = StreamConfig {
    channels: 2,
    sample_rate: 48_000,
    buffer_size: BufferSize::Default,
};

fn main() -> Result<()> {
    // Bracket discovery with direct opens so a warmed driver can't explain a win.
    type Probe = fn() -> Result<()>;
    let direct: Probe = || compare(false);
    let default: Probe = || compare(true);
    let mut failures = 0;
    for (name, probe) in [
        ("direct", direct),
        ("default", default),
        ("default", default),
        ("direct", direct),
        ("Retroflux", retroflux),
        ("enumeration", enumerate),
    ] {
        eprintln!("Starting {name}");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(probe().map_err(|e| e.to_string()));
        });
        // Don't start another stream if the driver still owns the previous one.
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => (),
            Ok(Err(error)) => {
                eprintln!("{name}: {error}");
                failures += 1;
            }
            Err(error) => return Err(format!("{name} did not finish: {error}").into()),
        }
    }
    if failures != 0 {
        return Err(format!("{failures} measurements failed").into());
    }
    Ok(())
}

fn retroflux() -> Result<()> {
    let start = Instant::now();
    let output = Output::open(None, 48_000.0, 32, 10)?;
    let elapsed = start.elapsed();
    println!(
        "Retroflux Output::open {elapsed:.2?}, {} Hz",
        output.stats().rate
    );
    Ok(())
}

fn enumerate() -> Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default output")?;
    let start = Instant::now();
    let ranges: Vec<_> = device.supported_output_configs()?.collect();
    let elapsed = start.elapsed();
    let max = ranges
        .iter()
        .map(|r| r.channels())
        .max()
        .ok_or("no formats")?;
    println!(
        "Enumeration alone {elapsed:.2?}: {} ranges, up to {max} channels",
        ranges.len()
    );
    Ok(())
}

fn compare(discover: bool) -> Result<()> {
    let method = if discover { "default" } else { "direct" };
    let start = Instant::now();
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default output")?;
    let found = Instant::now();
    if discover {
        let default = device.default_output_config()?;
        if default.sample_format() != SampleFormat::F32 || default.config() != STEREO {
            return Err(
                format!("cannot compare with 48 kHz stereo f32: default is {default:?}").into(),
            );
        }
    }
    let selected = Instant::now();
    let (tx, rx) = mpsc::sync_channel(1);
    let errors = tx.clone();
    let stream = device.build_output_stream(
        STEREO,
        move |samples: &mut [f32], _| {
            samples.fill(0.0);
            let _ = tx.try_send(Ok(Instant::now()));
        },
        move |error| {
            let _ = errors.try_send(Err(error));
        },
        None,
    )?;
    let built = Instant::now();
    stream.play()?;
    let playing = Instant::now();
    let callback = rx.recv_timeout(Duration::from_secs(2))??;
    drop(stream);
    println!(
        "{method}: device={:.2?} select={:.2?} build={:.2?} play={:.2?} total={:.2?} first callback from start={:.2?}",
        found - start,
        selected - found,
        built - selected,
        playing - built,
        playing - start,
        callback - start
    );
    Ok(())
}
