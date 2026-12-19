use std::time::{Duration, Instant};

use retroflux_audio::AudioRecorder;
use retroflux_core::{AvInfo, AvSink, SaveState, Step};
use retroflux_input::ScriptedInput;
use retroflux_player::{Command, Error, Player, State, Tick};
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, NativeSession};

#[test]
fn pause_advance_restore_and_resume_on_the_callers_clock() {
    let now = Instant::now();
    let (mut player, mut frames) = Player::new(now);
    let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
    let mut audio = AudioRecorder::default();
    let mut input = ScriptedInput::default();
    assert!(player.configure(session.av_info()));
    assert!(
        player
            .tick(now, &mut session, &mut audio, &mut input)
            .unwrap()
            .published
    );
    let first = frames
        .latest()
        .unwrap()
        .0
        .take_upload()
        .unwrap()
        .unwrap()
        .2
        .to_vec();
    let saved = session
        .capture_state(&mut player.host(&mut audio, &mut input))
        .unwrap();
    assert_eq!(
        player
            .tick(now, &mut session, &mut audio, &mut input)
            .unwrap(),
        Tick::default()
    );
    player.command(Command::Pause, now);
    let later = now + Duration::from_secs(30);
    assert_eq!(player.deadline(), None);
    assert!(
        !player
            .tick(later, &mut session, &mut audio, &mut input)
            .unwrap()
            .stepped
    );
    player.command(Command::Advance, later);
    assert!(
        player
            .tick(later, &mut session, &mut audio, &mut input)
            .unwrap()
            .published
    );
    let second = frames
        .latest()
        .unwrap()
        .0
        .take_upload()
        .unwrap()
        .unwrap()
        .2
        .to_vec();
    assert_ne!(first, second);
    assert_eq!(player.state(), State::Paused);
    assert_eq!(player.deadline(), None);
    session
        .restore_state(&mut player.host(&mut audio, &mut input), &saved)
        .unwrap();
    player.command(Command::Resume, later);
    assert!(
        player
            .tick(later, &mut session, &mut audio, &mut input)
            .unwrap()
            .published
    );
    assert_eq!(
        frames.latest().unwrap().0.take_upload().unwrap().unwrap().2,
        second
    );
    assert_eq!(player.stats().steps, 3);
    assert_eq!(player.stats().stalls, 0);
    assert_eq!(audio.samples().len(), 2400);
}

#[test]
fn rejected_negotiation_retains_the_last_mode_and_shutdown_publishes_final_geometry() {
    struct Feedback;
    impl AvSink for Feedback {
        fn configure(&mut self, info: AvInfo) -> bool {
            info.frames_per_second <= 120.0
        }
    }
    let now = Instant::now();
    let (mut player, mut frames) = Player::with_feedback(now, Feedback);
    let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
    let mode = session.av_info();
    assert!(player.configure(mode));
    let mut resized = mode;
    resized.geometry.aspect_ratio = Some(2.0);
    player
        .tick_with(
            now,
            &mut AudioRecorder::default(),
            &mut ScriptedInput::default(),
            |mut host, _, _| {
                use retroflux_core::Session;
                session.step(&mut host).unwrap();
                assert!(host.av.configure(resized));
                assert!(!host.av.configure(AvInfo {
                    frames_per_second: 200.0,
                    ..mode
                }));
                Ok::<_, ()>(Step::Shutdown)
            },
        )
        .unwrap();
    assert_eq!(frames.latest().unwrap().1, resized.geometry);
    assert_eq!(player.mode(), Some(resized));
    assert_eq!(player.state(), State::Finished);
    player.command(Command::Resume, now);
    assert_eq!(player.deadline(), None);
}

#[test]
fn failed_step_is_terminal_and_never_retried() {
    let now = Instant::now();
    let (mut player, mut frames) = Player::new(now);
    let mut audio = AudioRecorder::default();
    let mut input = ScriptedInput::default();
    let mut fail = |player: &mut Player| {
        player.tick_with(now, &mut audio, &mut input, |_, _, _| Err("failed"))
    };
    assert!(matches!(fail(&mut player), Err(Error::Unconfigured)));
    assert!(
        player.configure(
            NativeSession::<Pulse>::load(Content::None)
                .unwrap()
                .av_info()
        )
    );
    assert!(matches!(fail(&mut player), Err(Error::Step("failed"))));
    assert_eq!(fail(&mut player).unwrap(), Tick::default());
    assert!(frames.latest().is_none());
    assert_eq!(player.stats().steps, 0);
}
