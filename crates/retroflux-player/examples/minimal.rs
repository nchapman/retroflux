//! Drive Pulse for one second of emulated time, without sleeping or opening devices.
use std::time::Instant;

use retroflux_audio::AudioRecorder;
use retroflux_input::ScriptedInput;
use retroflux_player::Player;
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, CoreError, NativeSession};

fn main() -> Result<(), CoreError> {
    let mut session = NativeSession::<Pulse>::load(Content::None)?;
    let (mut player, mut frames) = Player::new(Instant::now());
    let mut audio = AudioRecorder::default();
    let mut input = ScriptedInput::default();
    if !player.configure(session.av_info()) {
        return Err("unsupported initial AV mode".into());
    }
    for _ in 0..60 {
        let Some(now) = player.deadline() else { break };
        player.tick(now, &mut session, &mut audio, &mut input)?;
    }
    let (video, _) = frames.latest().ok_or("no video")?;
    let (width, height, _) = video.take_upload()?.ok_or("no pixels")?;
    println!(
        "{} steps, {width}x{height}, {} stereo samples",
        player.stats().steps,
        audio.samples().len()
    );
    Ok(())
}
