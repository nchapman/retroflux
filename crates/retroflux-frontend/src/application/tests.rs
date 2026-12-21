use super::*;
use crate::{Command, Library, Status, pad};
use retroflux_video::{FramePublisher, Scale, frame_channel};

// Exercise the actual browser, layout, input routing and pause menu with
// no window, sound device or emulator worker.
#[derive(Default)]
struct Surface {
    draws: usize,
    video_draws: usize,
    cleared: bool,
    scales: Vec<Scale>,
    effects: Vec<bool>,
    reject_scanlines: bool,
    labels: Vec<Option<String>>,
}

impl Presentation for Surface {
    fn clear_frame(&mut self) {
        self.cleared = true;
    }
    fn set_scale(&mut self, scale: Scale) {
        self.scales.push(scale);
    }
    fn set_scanlines(&mut self, enabled: bool) -> AppResult<()> {
        self.effects.push(enabled);
        if enabled && self.reject_scanlines {
            return Err("unsupported effect".into());
        }
        Ok(())
    }
    fn set_notification(&mut self, label: Option<&str>) {
        self.labels.push(label.map(str::to_owned));
    }
    fn draw_latest(
        &mut self,
        _: (u32, u32),
        frames: &mut retroflux_video::FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        self.video_draws += 1;
        if frames.latest().is_none() {
            return Ok(false);
        }
        before_present();
        Ok(true)
    }
    fn draw_ui<M>(
        &mut self,
        _: (u32, u32),
        _: &mut Ui,
        _: &Frame<M>,
        _: Option<(
            &mut retroflux_video::SoftwareVideo,
            retroflux_core::Geometry,
        )>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        self.draws += 1;
        before_present();
        Ok(false)
    }
}

#[derive(Default)]
struct Recorder {
    paused: Vec<bool>,
    actions: Vec<Command>,
    inputs: std::collections::VecDeque<pad::Input>,
    status: Option<Status>,
}

impl Control for Recorder {
    fn command(&mut self, command: Command) {
        self.actions.push(command);
    }
    fn set_paused(&mut self, paused: bool) {
        self.paused.push(paused);
    }
    fn status(&mut self) -> Option<Status> {
        self.status.take()
    }
    fn input(&mut self) -> Option<pad::Input> {
        self.inputs.pop_front()
    }
}

impl Backend for GameScreen<Recorder> {
    type Control = Recorder;
    fn screen(&mut self) -> Option<&mut Self> {
        Some(self)
    }
    fn finish(self) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn all_wrappers_launch_pause_recover_and_return_to_the_same_selection() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Rg40xxV,
        Platform::MiyooMini,
    ] {
        let size = if matches!(platform, Platform::Rg40xxV | Platform::MiyooMini) {
            (640, 480)
        } else {
            (1024, 768)
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        std::fs::create_dir_all(root.join("pulse")).unwrap();
        for name in ["First.pulse", "Second.pulse"] {
            std::fs::write(root.join("pulse").join(name), [0]).unwrap();
        }
        let menu = Menu::with_storage(
            Library {
                root,
                options: Default::default(),
            },
            temp.path().into(),
            true,
            &["pulse"],
        );
        let mut app = Application::new(platform, menu);
        let mut surface = Surface::default();
        let end = Instant::now() + Duration::from_secs(5);
        while app.menu.loading() {
            assert!(Instant::now() < end);
            app.update();
            std::thread::yield_now();
        }
        app.draw(&mut surface, size, || {}).unwrap();
        assert!(!app.can_go_back());
        app.input(Event::Button(Button::A, false));
        while app.menu.loading() {
            assert!(Instant::now() < end);
            app.update();
            std::thread::yield_now();
        }
        app.draw(&mut surface, size, || {}).unwrap();
        app.input(Event::Button(Button::Down, false));
        // All game actions can be reached from the visible menu; opening
        // details and returning must keep the same launch target.
        app.input(Event::Button(Button::Y, false));
        assert!(!app.playable());
        assert!(app.input(Event::Button(Button::A, false)).is_none());
        assert!(!app.playable());
        assert!(app.input(Event::Button(Button::X, false)).is_none());
        app.input(Event::Back);
        assert!(app.playable());
        let launch = if matches!(platform, Platform::Android) {
            app.input(Event::Button(Button::Y, false));
            app.input(Event::Button(Button::Down, false));
            app.input(Event::Button(Button::Down, false));
            app.input(Event::Button(Button::A, false)).unwrap()
        } else {
            app.input(Event::Button(Button::X, false)).unwrap()
        };
        assert_eq!(launch.platform, platform);
        assert!(launch.fresh);
        assert_eq!(launch.game.name, "Second");
        let (_, frames) = frame_channel();
        app.start(Ok(GameScreen::new(
            launch.platform,
            launch.game.name,
            frames,
            None,
            Recorder::default(),
        )));
        assert!(app.can_go_back());
        let pointer = |down| Event::Pointer {
            down,
            x: 40.0,
            y: 40.0,
        };
        app.input(pointer(true));
        app.reset_graphics();
        app.input(pointer(false));
        assert!(!app.game().unwrap().menu_open());
        app.input(pointer(true));
        app.input(pointer(false));
        app.reset_graphics();
        assert!(app.game().unwrap().menu_open());
        app.draw(&mut surface, size, || {}).unwrap();
        assert_eq!(surface.draws, 3);
        app.input(Event::Back);
        let screen = app.game().unwrap();
        assert_eq!(screen.control.paused, [true, false]);
        assert!(screen.control.actions.is_empty());
        app.finished(Some(&mut surface));
        assert!(surface.cleared);
        assert_eq!(
            surface.video_draws, 0,
            "only the library and pause menu were drawn"
        );
        assert!(!app.playing());
        let retry = app.input(Event::Button(Button::A, false)).unwrap();
        assert!(!retry.fresh);
        assert_eq!(retry.game.path, launch.game.path);
    }
}

#[test]
fn held_library_buttons_repeat_only_navigation_and_disarm_on_focus_loss() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Android, Menu::default());
    let mut pad = Pad::default();
    let now = Instant::now();
    pad.buttons[Button::A as usize] = true;
    assert!(matches!(
        app.poll(now, pad),
        Some(Event::Button(Button::A, false))
    ));
    assert!(app.deadline().is_none());
    pad.buttons[Button::Down as usize] = true;
    assert!(matches!(
        app.poll(now, pad),
        Some(Event::Button(Button::Down, false))
    ));
    let due = app.deadline().unwrap();
    assert!(matches!(
        app.poll(due, pad),
        Some(Event::Button(Button::Down, true))
    ));
    app.reset_input();
    assert!(app.deadline().is_none());
}

fn running_game() -> (Application<GameScreen<Recorder>>, FramePublisher) {
    let platform = Platform::TrimuiBrick;
    let mut app = Application::new(platform, Menu::default());
    let (publisher, frames) = frame_channel();
    app.start(Ok(GameScreen::new(
        platform,
        "Pulse".into(),
        frames,
        None,
        Recorder::default(),
    )));
    (app, publisher)
}

#[test]
fn pause_background_does_not_count_as_the_first_game_presentation() {
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};

    let (mut app, mut video) = running_game();
    let mut surface = Surface::default();
    let size = (1024, 768);
    let waiting = app
        .draw(&mut surface, size, || panic!("no frame yet"))
        .unwrap();
    assert!(waiting.presented.is_none());
    assert!(app.awaiting_frame);

    let sampled = Instant::now();
    video.submit_frame(VideoFrame {
        data: &[0, 0],
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    let geometry = Geometry {
        width: 1,
        height: 1,
        aspect_ratio: None,
    };
    assert!(video.publish_sampled(geometry, sampled).unwrap());
    app.input(Event::Back);
    let paused = app.draw(&mut surface, size, || {}).unwrap();
    assert!(paused.presented.is_none());
    assert!(app.awaiting_frame);

    app.input(Event::Back);
    let resumed = app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(resumed.presented.unwrap().sampled, sampled);
    assert!(!app.awaiting_frame);
    assert_eq!(surface.video_draws, 2, "waiting and resumed, never paused");
}

#[test]
fn failed_scanlines_are_cleared_once_without_losing_scale_on_surface_reset() {
    use crate::settings::{Frontend, Snapshot};
    let (mut app, _) = running_game();
    let mut surface = Surface {
        reject_scanlines: true,
        ..Surface::default()
    };
    let mut front = Frontend::default();
    front.video.scale = Scale::Integer;
    front.video.scanlines = Some(true);
    let settings = Snapshot {
        front,
        game: true,
        options: vec![],
        categories: vec![],
        descriptors: vec![],
        disc: None,
    };
    app.input(Event::Back);
    app.game().unwrap().control.status = Some(Status {
        settings: Some(settings.into()),
        ..Status::default()
    });
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    app.input(Event::Back);
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    app.reset_graphics();
    app.draw(&mut surface, (1024, 768), || {}).unwrap();

    assert_eq!(surface.scales, [Scale::Integer, Scale::Integer]);
    assert_eq!(surface.effects, [true, false]);
    assert_eq!(
        app.game().unwrap().control.actions,
        [Command::EffectUnavailable]
    );
}

#[test]
fn persistent_indicator_yields_to_the_pause_menu_and_returns_on_resume() {
    let (mut app, _) = running_game();
    let mut surface = Surface::default();
    app.game().unwrap().control.status = Some(Status {
        indicator: Some("Muted"),
        ..Status::default()
    });
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert!(app.deadline().is_none());
    app.input(Event::Back);
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    app.input(Event::Back);
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert_eq!(
        surface.labels,
        [Some("Muted".into()), None, Some("Muted".into())]
    );
}

#[test]
fn shortcuts_stay_blocked_until_the_load_succeeds() {
    use pad::Input;

    let (mut app, _) = running_game();
    let mut surface = Surface::default();
    let screen = app.game().unwrap();
    screen.control.inputs.extend([
        Input::Shortcut(Command::Mute),
        Input::Key(Key::Toggle, false),
        Input::Shortcut(Command::Reset),
    ]);
    screen.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert!(screen.menu_open());
    assert_eq!(screen.control.actions, [Command::Mute]);

    screen
        .control
        .inputs
        .push_back(Input::Shortcut(Command::Save));
    screen.control.status = Some(Status {
        loaded: true,
        ..Status::default()
    });
    screen.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert!(!screen.menu_open());
    assert_eq!(screen.control.paused, [true, false]);
    screen
        .control
        .inputs
        .push_back(Input::Shortcut(Command::ToggleFast));
    screen.process_input();
    assert_eq!(screen.control.actions, [Command::Mute, Command::ToggleFast]);
}

#[test]
fn returning_to_the_library_requires_a_neutral_pad_before_confirm() {
    let (mut app, _) = running_game();
    let now = Instant::now();
    let mut pad = Pad::default();
    pad.buttons[Button::A as usize] = true;
    assert!(app.poll(now, Pad::default()).is_none());
    app.finished(None::<&mut Surface>);
    assert!(app.poll(now, pad).is_none());
    assert!(app.poll(now, Pad::default()).is_none());
    assert!(matches!(
        app.poll(now, pad),
        Some(Event::Button(Button::A, false))
    ));
}
