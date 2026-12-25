//! Lossless temporary input for versions of GB's rft predating .rfr support.
use retroflux_recording::{Frame, Recording, Replay};
use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let mut replay = Replay::open(&args.next().ok_or("missing recording")?)?;
    let path = args.next().ok_or("missing output")?;
    let steps = usize::try_from(replay.frames())?;
    let mut output = Recording::create(&path, replay.content())?;
    for _ in 0..steps {
        output.push(Frame(replay.read_frame()?))?;
    }
    output.publish(steps, |temp| {
        let raw = Replay::open(temp)?;
        if raw.frames() != replay.frames() || raw.checksum() != replay.checksum() {
            return Err("legacy recording identity mismatch".into());
        }
        Ok(())
    })
}
