//! Exercise the shared SDL host lifecycle against the real Pulse export.
#[path = "../../../tests/support/mod.rs"]
mod support;

use retroflux_core::Geometry;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Presentation};
use retroflux_handheld::{Action, Profile, Session, Storage, verify_state};
use retroflux_input::{Button, Pad};
use retroflux_ui::clean::Transition;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct TestDevice;
impl Profile for TestDevice {
    fn data_directory(&self) -> &str {
        "data"
    }
    fn platform(&self) -> retroflux_frontend::Platform {
        retroflux_frontend::Platform::TrimuiBrick
    }
}

#[derive(Default)]
struct Surface {
    library: usize,
    video: usize,
    paused: usize,
}

impl Presentation for Surface {
    fn game_transition(&self, _: Transition) -> Transition {
        // This surface counts pause backgrounds, not launch overlays.
        Transition::Instant
    }
    fn clear_frame(&mut self) {}
    fn set_scale(&mut self, _: Scale) {}

    fn draw_latest(
        &mut self,
        _: (u32, u32),
        frames: &mut FrameReceiver,
        present: impl FnOnce(),
    ) -> AppResult<bool> {
        let Some((video, _)) = frames.latest() else {
            return Ok(false);
        };
        let Some((w, h, pixels)) = video.take_upload()? else {
            return Ok(false);
        };
        assert_eq!((w, h, pixels.len()), (16, 8, 16 * 8 * 4));
        self.video += 1;
        present();
        Ok(true)
    }
    fn draw_ui<M>(
        &mut self,
        _: (u32, u32),
        _: &mut Ui,
        _: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        present: impl FnOnce(),
    ) -> AppResult<bool> {
        if let Some((_, geometry)) = background {
            assert_eq!((geometry.width, geometry.height), (16, 8));
            self.paused += 1;
        } else {
            self.library += 1;
        }
        present();
        Ok(false)
    }
}

#[test]
fn unfocused_session_waits_for_events_after_one_dirty_draw() -> AppResult<()> {
    let root = support::TestDir::new("idle");
    let storage = Storage::local(TestDevice, &root.0)?;
    let app = storage.application([])?;
    let mut session = Session::new(app, (1024, 768), None, |_| panic!("unexpected launch"));
    session.set_focused(false);
    let mut surface = Surface::default();
    assert_eq!(session.update(&mut surface)?, 1000);
    assert_eq!(surface.library, 1);
    assert_eq!(session.render_with(|_, _, _| panic!("idle redraw"))?, 1000);
    session.dirty = true;
    assert_eq!(
        session.render_with(|_, _, _| Ok(retroflux_frontend::Draw {
            retry: true,
            ..Default::default()
        }))?,
        16
    );
    assert_eq!(session.render(&mut surface)?, 1000);
    assert_eq!(surface.library, 2);
    session.app.shutdown(Ok(()))
}

#[test]
fn session_launches_pulse_and_round_trips_the_paused_frame() -> AppResult<()> {
    let pulse = support::build_core("retroflux-pulse-libretro");
    let root = support::TestDir::new("handheld");
    let storage = Storage::local(TestDevice, &root.0)?;
    let mut app = storage.application([])?;
    let end = Instant::now() + Duration::from_secs(5);
    let mut fixture = Surface::default();
    while !retroflux_handheld::fixture_ready(&mut app) {
        assert!(Instant::now() < end, "missing Pulse");
        if app.update() {
            app.draw(&mut fixture, (1024, 768), || {})?;
        }
        std::thread::yield_now();
    }
    // Model a coalescing OS wake: a full slot already guarantees a turn.
    // The worker publishes before waking and the owner rearms before draining.
    let (wake, wakes) = std::sync::mpsc::sync_channel(1);
    app.set_waker(move || {
        let _ = wake.try_send(());
    });
    let playback = app.playback_waker();
    let mut session = Session::new(app, (1024, 768), None, |launch| {
        let pulse = pulse.clone();
        Game::start_libretro_with_audio(
            launch,
            &storage.saves,
            move || {
                #[allow(unsafe_code)]
                // SAFETY: The workspace Pulse fixture runs synchronously on one worker.
                unsafe { retroflux_libretro::LibretroCore::open_reusable(pulse) }
                    .map_err(|e| e.to_string())
            },
            playback.clone(),
            |_, _| None,
        )
    });
    let mut surface = Surface::default();
    assert!((1..=1000).contains(&session.update(&mut surface)?));
    assert_eq!(surface.library, 1);
    assert!(!session.dirty);
    assert!(session.handle(Action::LibrarySize));
    assert!(!session.app.playable());
    assert!(session.handle(Action::Menu));
    assert!(session.app.playable());

    let mut pad = Pad::default();
    pad.buttons[Button::A as usize] = true;
    assert!(session.handle(Action::Pad(pad)));
    session.set_focused(false);
    // A complete SDL focus round trip can precede the next update.
    assert!(!session.app.game().unwrap().running());
    session.set_focused(true);
    let game = session.app.game().unwrap();
    assert!(game.running());
    let end = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        verify_state(&mut session.app, end, || unreachable!())
            .unwrap_err()
            .to_string(),
        "Pause failed"
    );

    // Like the host, redraw on the worker wake after frame publication.
    let next_wake = || {
        // The caller reports which phase timed out at the shared deadline.
        if let Err(error) = wakes.recv_timeout(end.saturating_duration_since(Instant::now())) {
            assert_eq!(error, std::sync::mpsc::RecvTimeoutError::Timeout);
        }
    };
    while surface.video == 0 {
        next_wake();
        assert!(Instant::now() < end, "no Pulse frame presented");
        session.dirty = true;
        session.update(&mut surface)?;
    }
    // The first visible frame on wake is the one we leave on the panel.
    // Submit Pause while still inhibited, even when there is no dirty event.
    session.app.require_resume_after_wake();
    let barrier = loop {
        if let Some((_, barrier)) = session.begin_durable_doze() {
            break barrier;
        }
        assert!(Instant::now() < end, "launch did not settle");
        let _ = wakes.recv_timeout(Duration::from_millis(10));
    };
    assert!(session.inhibited());
    let playing_frames = surface.video;
    assert!(session.handle(Action::Menu));
    barrier.recv_timeout(Duration::from_secs(2))??;
    // An asynchronous swap is not yet a presented Pause.
    let wait = session.render_with(|_, _, _| {
        Ok(retroflux_frontend::Draw {
            retry: true,
            ..Default::default()
        })
    })?;
    assert_eq!(wait, 16);
    assert!(session.deepen_doze().is_none());
    session.update(&mut surface)?;
    assert_eq!(
        surface.paused, 1,
        "retained the last game frame instead of Pause"
    );
    session.dirty = true;
    session.update(&mut surface)?;
    assert_eq!(surface.paused, 1);
    session
        .deepen_doze()
        .unwrap()
        .recv_timeout(Duration::from_secs(2))??;
    session.update(&mut surface)?;
    assert_eq!(surface.video, playing_frames);
    assert_eq!(surface.paused, 1);
    session.wake_doze();
    session.update(&mut surface)?;
    assert_eq!(surface.paused, 2);
    let game = session.app.game().unwrap();
    assert!(!game.running());
    // A missed swap at the supervisor's prepare deadline gets a busy
    // response and cancellation, not permission to sleep or resume play.
    let (_, barrier) = session.begin_durable_doze().unwrap();
    barrier.recv_timeout(Duration::from_secs(2))??;
    assert!(session.deepen_doze().is_none());
    session.restore();
    assert!(!session.inhibited());
    assert!(!session.app.game().unwrap().running());

    // A normal Menu round trip is still independent of Power.
    assert!(session.handle(Action::Menu));
    assert!(session.app.game().unwrap().running());
    assert!(session.handle(Action::Menu));
    session.update(&mut surface)?;
    assert_eq!(surface.paused, 3);
    verify_state(&mut session.app, end, next_wake)?;
    playback();
    wakes.try_recv().expect("verification must rearm playback");
    session.app.close()?;
    assert!(session.handle(Action::Menu));
    assert!(!session.app.playable());
    assert!(!session.handle(Action::Menu));
    assert!(!session.handle(Action::Quit));
    Ok(())
}
