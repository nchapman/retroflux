use super::*;
use retroflux_input::Button;

#[test]
fn controller_samples_keep_ports_separate_and_clear_together_on_suspend() {
    let playback = Playback {
        controls: Arc::default(),
        worker: None,
    };
    let mut pads = [Pad::default(); PLAYERS];
    pads[1].buttons[Button::A as usize] = true;
    playback.send(Command::Resume);
    playback.send(Command::Pads(pads));
    assert_eq!(playback.controls.state.lock().unwrap().pads, pads);
    playback.send(Command::Suspend);
    playback.send(Command::Pads(pads));
    assert_eq!(
        playback.controls.state.lock().unwrap().pads,
        [Pad::default(); PLAYERS]
    );
}

#[test]
fn video_only_resume_primes_the_converter_without_overriding_audio_rates() {
    let mut mode = AvInfo {
        geometry: retroflux_core::Geometry {
            width: 16,
            height: 8,
            aspect_ratio: None,
        },
        frames_per_second: 60.0,
        sample_rate_hz: 0.0,
    };
    assert_eq!(initial_audio_rate(mode), 48_000.0);
    mode.sample_rate_hz = 32_768.0;
    assert_eq!(initial_audio_rate(mode), 32_768.0);
}
