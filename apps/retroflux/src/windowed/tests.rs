use retroflux_core::AvSink;
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, NativeSession};

use super::*;

#[test]
fn a_display_holding_the_first_upload_cannot_stop_core_audio_or_input() {
    let args = crate::cli().get_matches_from([
        "retroflux",
        "run",
        "--core",
        "unused",
        "--mute",
        "--no-gamepads",
    ]);
    let args = args.subcommand_matches("run").unwrap();
    let (mut playback, mut frames, mut keys) = Playback::new(args);
    let (_stop, pacing) = playback_loop();
    let mut keyboard = Keyboard::default();
    keyboard.key(KeyCode::KeyZ, true);
    keys.write(keyboard.clone());

    thread::scope(|scope| {
        let (first, ready) = mpsc::channel();
        let (resume, acquired) = mpsc::channel();
        let (complete, done) = mpsc::channel();
        let worker = scope.spawn(move || {
            let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
            assert!(playback.clock.configure(session.av_info()));
            let mut sent = false;
            playback
                .play(&mut session, args, Some(8), pacing, || {
                    if !sent {
                        // A test-only rendezvous establishes which frame is held.
                        first.send(()).unwrap();
                        acquired.recv().unwrap();
                        sent = true;
                    }
                })
                .unwrap();
            complete
                .send((playback.report.steps, playback.report.audio.0))
                .unwrap();
        });
        ready.recv().unwrap();
        let (video, _) = frames.latest().unwrap();
        let (_, _, first) = video.take_upload().unwrap().unwrap();
        assert_eq!(first[..4], [255, 0, 0, 255]);
        // Coalesce loss and restoration of focus before the second step.
        keyboard.focus(false);
        keys.write(keyboard.clone());
        keyboard.focus(true);
        keys.write(keyboard);
        resume.send(()).unwrap();

        // No second draw, input event, or acknowledgement until the full budget.
        assert_eq!(
            done.recv_timeout(Duration::from_secs(5)).unwrap(),
            (8, 6400)
        );
        worker.join().unwrap();
        assert_eq!(first[..4], [255, 0, 0, 255]);
        let (video, _) = frames.latest().unwrap();
        let (_, _, last) = video.take_upload().unwrap().unwrap();
        // One step left to 15, then six right to 5 before the last submission.
        assert_eq!(last[20..24], [0, 255, 0, 255]);
    });
}
