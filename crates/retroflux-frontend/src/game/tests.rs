use super::*;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{Scale, SoftwareVideo, frame_channel};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Worker {
    commands: Vec<Command>,
    inputs: VecDeque<Input>,
    statuses: VecDeque<Status>,
    labels: Vec<Option<String>>,
    paused: Vec<bool>,
}

impl Control for Worker {
    fn command(&mut self, command: Command) {
        self.commands.push(command);
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused.push(paused);
    }

    fn status(&mut self) -> Option<Status> {
        self.statuses.pop_front()
    }

    fn input(&mut self) -> Option<Input> {
        self.inputs.pop_front()
    }

    fn label(&mut self, text: Option<&str>) {
        self.labels.push(text.map(str::to_owned));
    }
}

// A native presenter has a game image but no software publication. Labels
// alone cannot draw or clear a composited overlay on that path.
#[derive(Default)]
struct Direct {
    draws: Vec<&'static str>,
    scales: Vec<Scale>,
}

impl Presentation for Direct {
    fn direct_frame(&self) -> bool {
        true
    }

    fn clear_frame(&mut self) {}
    fn set_scale(&mut self, scale: Scale) {
        self.scales.push(scale);
    }

    fn draw_latest(
        &mut self,
        _: (u32, u32),
        _: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        self.draws.push("game");
        Ok(false)
    }

    fn draw_overlay<M>(
        &mut self,
        _: (u32, u32),
        _: &mut Ui,
        _: &Frame<M>,
        _: &mut FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<Draw> {
        self.draws.push("toast");
        Ok(Draw::default())
    }

    fn draw_ui<M>(
        &mut self,
        _: (u32, u32),
        _: &mut Ui,
        _: &Frame<M>,
        _: Option<(&mut SoftwareVideo, retroflux_core::Geometry)>,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        self.draws.push("pause");
        Ok(false)
    }
}

fn game(platform: Platform) -> GameScreen<Worker> {
    let (_, frames) = frame_channel();
    GameScreen::new(platform, "Test".into(), frames, None, Worker::default())
}

fn draw(game: &mut GameScreen<Worker>, direct: &mut Direct, now: Instant) {
    game.prepare(direct, now, None);
    let draw = game
        .draw_with_library::<()>(direct, (640, 480), || {}, now, || unreachable!())
        .unwrap();
    assert!(draw.presented.is_none());
}

#[test]
fn only_the_final_committed_scale_reaches_each_surface() {
    let status = |scale| Status {
        settings: Some(Arc::new(Snapshot {
            front: crate::settings::Frontend {
                video: Video { scale },
                ..Default::default()
            },
            geometry: None,
            disc: None,
            game: true,
            options: vec![],
            categories: vec![],
            descriptors: vec![],
        })),
        ..Default::default()
    };
    let (_, frames) = frame_channel();
    let mut game = GameScreen::new(
        Platform::Desktop,
        "Test".into(),
        frames,
        Some(Video { scale: Scale::Fit }),
        Worker::default(),
    );
    let mut direct = Direct::default();
    let now = Instant::now();
    game.prepare(&mut direct, now, None);
    game.control.statuses.push_back(status(Scale::Fit));
    game.prepare(&mut direct, now, None);
    game.control
        .statuses
        .extend([status(Scale::Native), status(Scale::Fit)]);
    game.prepare(&mut direct, now, None);
    assert_eq!(direct.scales, [Scale::Fit]);

    game.control.statuses.extend([
        status(Scale::Native),
        status(Scale::Integer),
        Status::default(),
    ]);
    game.prepare(&mut direct, now, None);
    game.control.statuses.push_back(status(Scale::Integer));
    game.prepare(&mut direct, now, None);
    assert_eq!(direct.scales, [Scale::Fit, Scale::Integer]);
    game.reset_graphics();
    game.prepare(&mut direct, now, None);
    game.prepare(&mut direct, now, None);
    assert_eq!(direct.scales, [Scale::Fit, Scale::Integer, Scale::Integer]);
}

#[test]
fn replacing_graphics_replays_a_live_notice_but_clears_one_that_expired_while_away() {
    let mut game = game(Platform::Android);
    let mut direct = Direct::default();
    let now = Instant::now();
    game.control.statuses.push_back(Status {
        message: "Saved".into(),
        ..Default::default()
    });
    draw(&mut game, &mut direct, now);
    game.reset_graphics();
    draw(&mut game, &mut direct, now + Duration::from_secs(1));
    game.reset_graphics();
    draw(&mut game, &mut direct, now + Duration::from_secs(2));
    assert_eq!(direct.draws, ["toast", "toast", "game"]);
    assert_eq!(
        game.control.labels,
        [Some("Saved".into()), Some("Saved".into()), None]
    );
    assert_eq!(game.deadline(), None);
}

#[test]
fn reset_confirmation_prompt_survives_worker_notices_until_expiry() {
    let mut game = game(Platform::Desktop);
    let mut direct = Direct::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert!(!game.confirm_reset(start));
    assert_eq!(game.deadline(), Some(at(3)));
    draw(&mut game, &mut direct, start);
    game.control.statuses.push_back(Status {
        indicator: Some("Muted"),
        message: "Autosaved".into(),
        ..Default::default()
    });
    draw(&mut game, &mut direct, at(1));
    assert_eq!(game.deadline(), Some(at(3)));
    draw(&mut game, &mut direct, at(3));
    assert_eq!(game.deadline(), None);
    assert_eq!(
        game.control.labels,
        [Some("Press H again to reset".into()), Some("Muted".into())]
    );
}

#[test]
fn reset_rearms_at_the_boundary_and_cancellation_reveals_only_live_notices() {
    let mut game = game(Platform::Desktop);
    let mut direct = Direct::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert!(!game.confirm_reset(start));
    assert!(!game.confirm_reset(at(3)));
    assert_eq!(game.deadline(), Some(at(6)));
    assert!(game.confirm_reset(at(6) - Duration::from_nanos(1)));
    assert!(!game.cancel_reset());
    assert_eq!(game.deadline(), None);

    assert!(!game.confirm_reset(at(6)));
    game.control.statuses.push_back(Status {
        message: "Saved".into(),
        ..Default::default()
    });
    draw(&mut game, &mut direct, at(6));
    assert_eq!(game.deadline(), Some(at(8)));
    assert!(game.cancel_reset()); // focus lost
    draw(&mut game, &mut direct, at(7));
    assert!(!game.confirm_reset(at(7)));
    draw(&mut game, &mut direct, at(8));
    assert_eq!(game.deadline(), Some(at(10)));
    assert!(game.cancel_reset());
    draw(&mut game, &mut direct, at(8));
    assert_eq!(
        game.control.labels,
        [
            Some("Press H again to reset".into()),
            Some("Saved".into()),
            Some("Press H again to reset".into()),
            None
        ]
    );
}

#[test]
fn repeated_notice_renews_the_deadline_without_replacing_the_display_list() {
    let mut game = game(Platform::MiyooMini);
    let mut direct = Direct::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let saved = |indicator| Status {
        message: "Saved".into(),
        indicator,
        ..Default::default()
    };
    game.control.statuses.push_back(saved(None));
    draw(&mut game, &mut direct, start);
    assert_eq!(game.deadline(), Some(at(2)));
    game.control.statuses.push_back(saved(Some("Muted")));
    game.prepare(&mut direct, at(1), None);
    assert!(game.scene.toast.as_ref().unwrap().frame.is_some());
    assert_eq!(game.deadline(), Some(at(3)));
    draw(&mut game, &mut direct, at(2));
    draw(&mut game, &mut direct, at(3));
    assert_eq!(game.deadline(), None);
    assert_eq!(
        game.control.labels,
        [Some("Saved".into()), Some("Muted".into())]
    );
    // An empty snapshot withdraws the notice immediately, not at its old deadline.
    game.control
        .statuses
        .extend([saved(None), Status::default()]);
    draw(&mut game, &mut direct, at(4));
    assert_eq!(game.deadline(), None);
    assert_eq!(direct.draws, ["toast", "toast", "toast", "game"]);
    assert_eq!(
        game.control.labels,
        [Some("Saved".into()), Some("Muted".into()), None]
    );
}

#[test]
fn pause_routes_the_latest_popup_and_a_matching_reply_resumes_once_after_ordered_commands() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let mut game = game(platform);
        let mut direct = Direct::default();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        assert!(!game.confirm_reset(start));
        draw(&mut game, &mut direct, start);
        game.control
            .inputs
            .push_back(Input::Key(Key::Toggle, false));
        game.control.statuses.push_back(Status {
            message: "Saved".into(),
            ..Default::default()
        });
        draw(&mut game, &mut direct, at(1));
        assert!(!game.cancel_reset());
        assert_eq!(game.scene.pause_label.as_deref(), Some("Saved"));
        assert!(game.scene.toast.is_none());
        game.control
            .inputs
            .extend([Key::Down, Key::Down, Key::Accept].map(|key| Input::Key(key, false)));
        game.process_input();
        let [Command::Preview, Command::LoadFromMenu(request)] = game.control.commands[..] else {
            panic!("expected preview before load");
        };
        game.control.statuses.push_back(Status {
            message: "Loading".into(),
            ..Default::default()
        });
        draw(&mut game, &mut direct, at(2));
        assert_eq!(game.scene.pause_label.as_deref(), Some("Loading"));
        assert_eq!(
            game.control.labels,
            [Some("Press H again to reset".into()), None]
        );
        game.control.statuses.extend([
            Status {
                menu_load: Some(request),
                loaded: true,
                message: "Loaded".into(),
                ..Default::default()
            },
            Status {
                indicator: Some("Muted"),
                ..Default::default()
            },
        ]);
        draw(&mut game, &mut direct, at(3));
        assert!(!game.menu_open());
        assert!(game.scene.pause_label.is_none());
        assert_eq!(game.deadline(), None);
        assert_eq!(game.control.paused, [true, false]);
        assert_eq!(
            game.control.labels,
            [
                Some("Press H again to reset".into()),
                None,
                Some("Muted".into())
            ]
        );
        assert_eq!(direct.draws, ["toast", "pause", "pause", "toast"]);
    }
}

#[test]
fn a_newer_notice_outlives_reset_and_expires_in_pause_without_replay_on_resume() {
    let mut game = game(Platform::Desktop);
    let mut direct = Direct::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert!(!game.confirm_reset(start));
    game.control.statuses.push_back(Status {
        indicator: Some("Muted"),
        message: "Saved".into(),
        ..Default::default()
    });
    draw(&mut game, &mut direct, at(2));
    assert_eq!(game.deadline(), Some(at(3)));
    draw(&mut game, &mut direct, at(3));
    assert_eq!(game.deadline(), Some(at(4)));
    game.key(Key::Toggle, false);
    draw(&mut game, &mut direct, at(3));
    assert_eq!(game.scene.pause_label.as_deref(), Some("Saved"));
    game.reset_graphics();
    draw(&mut game, &mut direct, at(4));
    assert!(game.menu_open());
    assert_eq!(game.deadline(), None);
    assert_eq!(game.scene.pause_label.as_deref(), Some("Muted"));
    game.key(Key::Back, false);
    draw(&mut game, &mut direct, at(5));
    assert_eq!(
        game.control.labels,
        [
            Some("Press H again to reset".into()),
            Some("Saved".into()),
            None,
            Some("Muted".into())
        ]
    );
    assert_eq!(direct.draws, ["toast", "toast", "pause", "pause", "toast"]);
}
