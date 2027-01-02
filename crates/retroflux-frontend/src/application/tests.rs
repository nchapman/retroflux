mod setup;
use super::*;
use crate::{Command, Library, Status, pad};
use retroflux_video::{FramePublisher, Scale, frame_channel};
use std::time::Duration;

// Exercise the actual browser, layout, input routing and pause menu with
// no window, sound device or emulator worker.
#[derive(Default)]
struct Surface {
    viewport: Option<Viewport>,
    draws: usize,
    video_draws: usize,
    last_menu_interactive: bool,
    cleared: bool,
    scales: Vec<Scale>,
    capture: Option<Vec<u16>>,
}

impl Presentation for Surface {
    fn clear_frame(&mut self) {
        self.cleared = true;
    }
    fn set_scale(&mut self, scale: Scale) {
        self.scales.push(scale);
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
        ui: &mut Ui,
        frame: &Frame<M>,
        _: Option<(
            &mut retroflux_video::SoftwareVideo,
            retroflux_core::Geometry,
        )>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        if let Some(pixels) = &mut self.capture {
            retroflux_ui::SoftwareRenderer::default().draw(ui, frame, pixels, 640)?;
        }
        self.viewport = Some(frame.viewport());
        self.draws += 1;
        self.last_menu_interactive = frame.confirm().is_some();
        before_present();
        Ok(false)
    }
}

#[derive(Default)]
struct Recorder {
    repeat: Option<Instant>,
    paused: Vec<bool>,
    labels: Vec<Option<String>>,
    actions: Vec<Command>,
    inputs: std::collections::VecDeque<pad::Input>,
    status: Option<Status>,
    finish_error: Option<String>,
    needs_consent: bool,
}

impl Control for Recorder {
    fn label(&mut self, label: Option<&str>) {
        self.labels.push(label.map(str::to_owned));
    }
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
    fn repeat_deadline(&self) -> Option<Instant> {
        self.control.repeat
    }
    fn screen(&mut self) -> Option<&mut Self> {
        Some(self)
    }
    fn needs_consent(&self) -> bool {
        self.control.needs_consent
    }
    fn finish(self) -> Result<(), String> {
        self.control.finish_error.map_or(Ok(()), Err)
    }
}

fn press_play(app: &mut Application<GameScreen<Recorder>>, button: Button) -> Launch {
    match app.input(Event::Button(button, false)) {
        Some(Request::Launch(launch)) => launch,
        _ => panic!("expected a launch"),
    }
}

fn open_first_system(app: &mut Application<GameScreen<Recorder>>) {
    assert!(!app.can_go_back() && !app.playable());
    assert!(app.input(Event::Button(Button::A, false)).is_none());
    settle(app);
    assert!(app.can_go_back() && app.playable());
}

fn settle(app: &mut Application<GameScreen<Recorder>>) {
    let end = Instant::now() + Duration::from_secs(5);
    while app.menu.loading() {
        assert!(Instant::now() < end);
        app.update();
        std::thread::yield_now();
    }
}

#[test]
fn a_theme_redraw_between_press_and_release_keeps_an_unchanged_button_live() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    std::fs::write(
        dir.path().join("theme.xml"),
        r#"<theme><view name="system">
        <textlist name="list"/><text name="ticker"><text>A very long title</text>
        <size>0.04 0.1</size><container>true</container><containerType>horizontal</containerType>
        <containerStartDelay>0</containerStartDelay></text></view></theme>"#,
    )
    .unwrap();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Default::default()).unwrap();
    let mut app: Application<GameScreen<Recorder>> = Application::new(Platform::Desktop, menu);
    let mut surface = Surface::default();
    let draw = |app: &mut Application<GameScreen<Recorder>>, surface: &mut Surface| {
        app.draw(surface, (640, 480), || {}).unwrap();
    };
    draw(&mut app, &mut surface);
    settle(&mut app);
    draw(&mut app, &mut surface);
    let tap = |down| Event::Pointer {
        down,
        x: 24.,
        y: 58.,
    };
    let tick = |app: &mut Application<GameScreen<Recorder>>| {
        let end = Instant::now() + Duration::from_secs(1);
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
    };
    tick(&mut app);
    // The window can deliver a new press before honoring a redraw request.
    app.input(tap(true));
    assert!(app.press.is_some());
    draw(&mut app, &mut surface);
    tick(&mut app);
    draw(&mut app, &mut surface);
    app.input(tap(false));
    assert!(app.can_go_back());
}

#[test]
fn all_wrappers_launch_pause_recover_and_return_to_the_same_selection() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let size = if matches!(platform, Platform::Handheld | Platform::MiyooMini) {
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
        settle(&mut app);
        app.draw(&mut surface, size, || {}).unwrap();
        open_first_system(&mut app);
        app.input(Event::Back);
        open_first_system(&mut app);
        app.input(Event::Button(Button::Down, false));
        // All game actions can be reached from the visible menu; opening
        // details and returning must keep the same launch target.
        app.input(Event::Button(Button::Y, false));
        assert!(!app.playable());
        assert!(app.input(Event::Button(Button::A, false)).is_none());
        assert!(!app.playable());
        assert!(app.input(Event::Button(Button::X, false)).is_none());
        app.input(Event::Back);
        assert!(!app.playable(), "Back from details restores Actions");
        app.input(Event::Back);
        assert!(app.playable());
        let launch = if matches!(platform, Platform::Android) {
            app.input(Event::Button(Button::Y, false));
            app.input(Event::Button(Button::Down, false));
            app.input(Event::Button(Button::Down, false));
            press_play(&mut app, Button::A)
        } else {
            press_play(&mut app, Button::X)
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
        assert_eq!(surface.draws, 2);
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
        let retry = press_play(&mut app, Button::A);
        assert!(!retry.fresh);
        assert_eq!(retry.game.path, launch.game.path);
    }
}

#[test]
fn a_player_can_decline_or_accept_another_games_saves() {
    let dir = tempfile::tempdir().unwrap();
    let games = dir.path().join("ROMs/gb");
    std::fs::create_dir_all(&games).unwrap();
    std::fs::write(games.join("Tetris.gb"), []).unwrap();
    let library = Library {
        root: dir.path().join("ROMs"),
        options: Default::default(),
    };
    let mut app = Application::<GameScreen<Recorder>>::new(
        Platform::Android,
        Menu::with_storage(library, dir.path().into(), true, &["gb"]),
    );
    let mut surface = Surface::default();
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    settle(&mut app);
    open_first_system(&mut app);
    let refuse = |app: &mut Application<GameScreen<Recorder>>, launch: Launch| {
        assert!(!launch.adopt);
        let (_, frames) = frame_channel();
        let control = Recorder {
            finish_error: Some("not this game's".into()),
            needs_consent: true,
            ..Recorder::default()
        };
        let screen = GameScreen::new(launch.platform, launch.game.name, frames, None, control);
        app.start(Ok(screen));
        app.finished(None::<&mut Surface>);
    };
    // Back has focus, so repeating A can't accept by accident.
    let launch = press_play(&mut app, Button::A);
    refuse(&mut app, launch);
    assert!(app.input(Event::Button(Button::A, false)).is_none());
    assert!(app.playable());

    let launch = press_play(&mut app, Button::A);
    refuse(&mut app, launch);
    app.input(Event::Button(Button::Down, false));
    let launch = press_play(&mut app, Button::A);
    assert!(launch.adopt && launch.fresh);
    assert_eq!(launch.game.path, games.join("Tetris.gb"));

    // An ordinary failure offers nothing.
    app.start(Err("broken".into()));
    app.input(Event::Button(Button::Down, false));
    assert!(app.input(Event::Button(Button::A, false)).is_none());
    assert!(app.playable());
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
    assert!(app.deadline(Instant::now()).is_none());
    pad.buttons[Button::Down as usize] = true;
    assert!(matches!(
        app.poll(now, pad),
        Some(Event::Button(Button::Down, false))
    ));
    let due = app.deadline(Instant::now()).unwrap();
    assert!(matches!(
        app.poll(due, pad),
        Some(Event::Button(Button::Down, true))
    ));
    app.reset_input();
    assert!(app.deadline(Instant::now()).is_none());
}

fn start_game(app: &mut Application<GameScreen<Recorder>>) -> FramePublisher {
    let (publisher, frames) = frame_channel();
    app.start(Ok(GameScreen::new(
        app.platform,
        "Pulse".into(),
        frames,
        None,
        Recorder::default(),
    )));
    publisher
}

fn running_game() -> (Application<GameScreen<Recorder>>, FramePublisher) {
    let mut app = Application::new(Platform::TrimuiBrick, Menu::default());
    let publisher = start_game(&mut app);
    (app, publisher)
}

fn library_app(base: &std::path::Path) -> Application<GameScreen<Recorder>> {
    let root = base.join("roms");
    std::fs::create_dir_all(root.join("gb")).unwrap();
    std::fs::write(root.join("gb/Pulse.gb"), []).unwrap();
    let menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        base.into(),
        true,
        &["gb"],
    );
    let mut app = Application::new(Platform::Desktop, menu);
    settle(&mut app);
    app.draw(&mut Surface::default(), (1024, 768), || {})
        .unwrap();
    if !app.playable() {
        open_first_system(&mut app);
    }
    app
}

#[test]
fn failed_launch_releases_the_library_without_waiting_for_a_host_poll() {
    let home = tempfile::tempdir().unwrap();
    let mut app = library_app(home.path());
    app.enable_library_metadata();
    app.update();
    press_play(&mut app, Button::A);
    assert_eq!(
        app.menu.last_metadata.take(),
        Some((MetadataScope::Library, false, vec![]))
    );
    app.start(Err("offline".into()));
    assert_eq!(
        app.menu.last_metadata.take(),
        None,
        "the error still covers the library"
    );
    app.input(Event::Back);
    assert_eq!(
        app.menu.last_metadata.take(),
        Some((MetadataScope::Library, true, vec![]))
    );
}

#[test]
fn interactive_hosts_schedule_metadata_only_for_an_active_library() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut app = library_app(home.path());
        app.platform = platform;
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        settle(&mut app);
        assert_eq!(app.menu.last_metadata, None);
        app.enable_automatic_metadata();
        app.update();
        assert_eq!(
            app.menu.last_metadata,
            Some((MetadataScope::Nearby, true, vec![]))
        );

        app.enable_library_metadata();
        let active = Some((MetadataScope::Library, true, vec![0]));
        let paused = Some((MetadataScope::Library, false, vec![]));
        app.update();
        assert_eq!(app.menu.last_metadata, active);
        app.set_activity(Activity::window(false, true));
        assert_eq!(app.menu.last_metadata, paused);
        app.update();
        assert_eq!(app.menu.last_metadata, paused);
        app.set_activity(Activity::window(true, true));
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        assert_eq!(app.menu.last_metadata, active);

        press_play(&mut app, Button::A);
        assert_eq!(app.menu.last_metadata, paused);
        app.update();
        assert_eq!(app.menu.last_metadata, paused);
        let _video = start_game(&mut app);
        app.update();
        assert_eq!(app.menu.last_metadata, paused);
        app.set_activity(Activity::window(false, true));
        app.finished(Some(&mut Surface::default()));
        app.update();
        assert_eq!(app.menu.last_metadata, paused);
        app.set_activity(Activity::window(true, true));
        app.draw(&mut Surface::default(), (640, 480), || {})
            .unwrap();
        assert_eq!(app.menu.last_metadata, active);

        app.input(Event::Back);
        app.update();
        assert_eq!(
            app.menu.last_metadata,
            Some((MetadataScope::Library, true, vec![])),
            "never submit the previous page's indices before layout"
        );
    }
}

fn publish(video: &mut FramePublisher) -> Instant {
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};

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
    sampled
}

#[test]
fn density_adjusts_the_baseline_without_rewriting_user_zoom() {
    for platform in [Platform::Android, Platform::Desktop] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        let mut surface = Surface::default();
        let mut draw = |dpi, size: (u32, u32), step, expected_percent, baseline: f32| {
            app.set_display_density_dpi(dpi);
            if let Some(step) = step {
                app.input(Event::Zoom(step));
            }
            app.draw(&mut surface, size, || {}).unwrap();
            assert_eq!(app.menu.percent(), expected_percent);
            let scale = surface.viewport.unwrap().scale() * 480. / size.1 as f32;
            let expected = baseline * f32::from(expected_percent) / 100.;
            assert!((scale - expected).abs() < 0.002, "{scale} vs {expected}");
        };
        let hd = (1920, 1080);
        draw(None, hd, None, 100, 1.);
        draw(Some(360), hd, None, 100, 1.155);
        draw(Some(360), hd, Some(10), 110, 1.155);
        draw(Some(240), (1280, 720), None, 110, 1.155);
        draw(Some(240), (720, 1280), None, 110, 1.155);
        draw(Some(270), hd, None, 110, 1.);
        draw(Some(240), hd, None, 110, 0.943);
        draw(Some(160), hd, None, 110, 0.90);
        draw(Some(320), hd, Some(0), 100, 1.089);
        draw(Some(0), hd, None, 100, 1.);
        draw(Some(640), hd, None, 100, 1.16);
        draw(None, hd, None, 100, 1.);
    }
}

#[test]
fn launch_base_replaces_density_but_composes_with_player_zoom() {
    for platform in [Platform::Desktop, Platform::TrimuiBrick, Platform::Android] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        let mut surface = Surface::default();
        app.input(Event::Zoom(5));
        app.configure_ui_base(Some("110"));
        for dpi in [None, Some(360), Some(160)] {
            app.set_display_density_dpi(dpi);
            app.draw(&mut surface, (1920, 1080), || {}).unwrap();
            assert_eq!(app.menu.percent(), 105);
            assert!((surface.viewport.unwrap().scale() - 2.25 * 1.155).abs() < 0.001);
        }
        app.input(Event::Zoom(0));
        app.draw(&mut surface, (1280, 720), || {}).unwrap();
        assert_eq!(app.menu.percent(), 100);
        assert!((surface.viewport.unwrap().scale() - 1.5 * 1.10).abs() < 0.001);
    }
}

#[test]
fn environment_base_composes_with_persisted_ui_size() {
    // Isolate the launch environment from other tests in this process.
    if std::env::var("RETROFLUX_UI_BASE").as_deref() != Ok("110") {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "application::tests::environment_base_composes_with_persisted_ui_size",
            ])
            .env("RETROFLUX_UI_BASE", "110")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    app.input(Event::Zoom(5));
    settle(&mut app);
    app.shutdown(Ok(())).unwrap();

    let mut app = library_app(temp.path());
    app.configure_ui_base(None);
    let mut surface = Surface::default();
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert_eq!(app.menu.percent(), 105);
    assert!((surface.viewport.unwrap().scale() - 1.6 * 1.155).abs() < 0.001);
    app.shutdown(Ok(())).unwrap();
    assert_eq!(library_app(temp.path()).menu.percent(), 105);
}

#[test]
fn invalid_launch_bases_keep_automatic_sizing() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Android, Menu::default());
    let mut surface = Surface::default();
    app.set_display_density_dpi(Some(360));
    for value in ["", "NaN", "inf", "foo", "74", "126", "110%"] {
        app.configure_ui_base(Some(value));
        app.draw(&mut surface, (1920, 1080), || {}).unwrap();
        assert!((surface.viewport.unwrap().scale() - 2.25 * 1.155).abs() < 0.001);
    }
}

#[test]
fn every_size_step_changes_clean_hit_targets() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Android, Menu::default());
    let mut surface = Surface::default();
    app.menu.apply(Message::Settings);
    for base in ["75", "100", "115.5", "125"] {
        app.configure_ui_base(Some(base));
        let mut last = 0;
        for percent in (75..=125).step_by(5) {
            app.input(Event::Zoom(percent - app.menu.percent() as i8));
            app.draw(&mut surface, (1920, 1080), || {}).unwrap();
            let frame = app.frame.as_ref().unwrap();
            let height = (0..1080)
                .filter(|&y| {
                    matches!(
                        frame.hit_test(1800., y as f32),
                        Some(Message::Step(1, true))
                    )
                })
                .count();
            assert!(height > last, "{base} base, {percent}%: {height} vs {last}");
            last = height;
        }
    }
}

#[test]
fn density_changes_reach_transitions_open_pause_and_hud_without_scaling_video() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    app.set_display_density_dpi(Some(360));
    app.input(Event::Zoom(25));
    let mut surface = Surface::default();
    let size = (1920, 1080);
    app.draw(&mut surface, size, || {}).unwrap();
    let library = surface.viewport.take().unwrap();
    assert!((library.scale() - 2.25 * 1.155 * 1.25).abs() < 0.003);
    press_play(&mut app, Button::A);
    let mut video = start_game(&mut app);
    publish(&mut video);
    app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(surface.viewport.take(), Some(library));
    app.game().unwrap().portal.fast_forward();
    app.draw(&mut surface, size, || {}).unwrap();
    app.input(Event::Back);
    app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(surface.viewport.take(), Some(library));
    app.set_display_density_dpi(None);
    app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(
        surface.viewport.take(),
        Viewport::new(1920, 1080, 480., 1.25)
    );
    app.input(Event::Back);
    app.game().unwrap().control.status = Some(Status {
        indicator: Some("Muted"),
        ..Status::default()
    });
    app.set_display_density_dpi(Some(360));
    app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(surface.viewport, Some(library));
    assert!(surface.scales.is_empty());
}

#[test]
fn a_display_change_reaches_the_game_screen_and_paces_the_portal() {
    let (mut app, _video) = running_game();
    let mut surface = Surface::default();
    let now = Instant::now();
    for (rate, ns) in [(Some(120_000), 8_333_334), (None, 16_666_667)] {
        app.set_display_refresh_millihertz(rate);
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        let screen = app.game().unwrap();
        screen.portal = Default::default();
        screen
            .portal
            .configure(retroflux_ui::clean::Transition::Reveal);
        screen.portal.tick(&mut screen.control, now, screen.cadence);
        assert_eq!(
            app.deadline(Instant::now()),
            Some(now + Duration::from_nanos(ns))
        );
        app.reset_graphics();
        assert_eq!(app.deadline(Instant::now()), None);
    }
}

#[test]
fn launch_composites_fresh_publications_and_quit_does_not_resume_or_flash_pause() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    press_play(&mut app, Button::A);
    let mut video = start_game(&mut app);
    let mut surface = Surface::default();
    let size = (1024, 768);
    for _ in 0..2 {
        let sampled = publish(&mut video);
        let draw = app.draw(&mut surface, size, || {}).unwrap();
        assert_eq!(draw.presented.unwrap().sampled, sampled);
        assert!(!surface.last_menu_interactive);
        app.input(Event::Back);
        assert!(!app.game().unwrap().menu_open());
    }
    assert_eq!(surface.draws, 2);
    let finish = |app: &mut Application<GameScreen<Recorder>>, surface: &mut Surface| {
        let screen = app.game().unwrap();
        screen.portal.fast_forward();
        app.draw(surface, size, || {}).unwrap();
    };
    finish(&mut app, &mut surface);
    assert_eq!(surface.video_draws, 1);
    app.input(Event::Back);
    app.draw(&mut surface, size, || {}).unwrap();
    let screen = app.game().unwrap();
    for key in [Key::Up, Key::Accept] {
        screen.key(key, false)
    }
    app.draw(&mut surface, size, || {}).unwrap();
    assert!(app.game().unwrap().control.actions.is_empty());
    finish(&mut app, &mut surface);
    app.reset_graphics();
    assert_eq!(app.game().unwrap().control.actions, [Command::Quit]);
    assert_eq!(app.game().unwrap().control.paused, [true]);
    assert!(
        !surface.last_menu_interactive,
        "showing the pause menu during teardown"
    );
}

#[test]
fn repeated_graphics_interruptions_during_quit_stop_once_without_resuming() {
    let (mut app, _video) = running_game();
    let screen = app.game().unwrap();
    screen.portal = Default::default();
    screen
        .portal
        .configure(retroflux_ui::clean::Transition::Reveal);
    screen.reset_graphics();
    screen.key(Key::Toggle, false);
    app.draw(&mut Surface::default(), (640, 480), || {})
        .unwrap();
    let screen = app.game().unwrap();
    for key in [Key::Up, Key::Accept] {
        screen.key(key, false);
    }
    assert!(screen.control.actions.is_empty());
    assert!(screen.deadline().is_some());
    app.reset_graphics();
    app.reset_graphics();
    let screen = app.game().unwrap();
    assert_eq!(screen.control.actions, [Command::Quit]);
    assert_eq!(screen.control.paused, [true]);
    assert!(screen.deadline().is_none());
}

#[test]
fn pause_background_does_not_count_as_the_first_game_presentation() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    press_play(&mut app, Button::A);
    let mut video = start_game(&mut app);
    let mut surface = Surface::default();
    let size = (1024, 768);
    let waiting = app
        .draw(&mut surface, size, || panic!("no frame yet"))
        .unwrap();
    assert!(waiting.presented.is_none());
    assert!(matches!(app.session, LibrarySession::AwaitingFrame { .. }));

    let sampled = publish(&mut video);
    app.input(Event::Back);
    let paused = app.draw(&mut surface, size, || {}).unwrap();
    assert!(paused.presented.is_none());
    assert!(matches!(app.session, LibrarySession::AwaitingFrame { .. }));

    app.input(Event::Back);
    let resumed = app.draw(&mut surface, size, || {}).unwrap();
    assert_eq!(resumed.presented.unwrap().sampled, sampled);
    assert!(matches!(app.session, LibrarySession::Playing(_)));
    assert_eq!(
        surface.video_draws, 1,
        "only resumed, never waiting or paused"
    );
}

#[test]
fn library_playtime_accumulates_once_on_return_and_shutdown() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    let mut surface = Surface::default();
    let size = (1024, 768);
    press_play(&mut app, Button::A);
    for sessions in 1..=2 {
        let mut video = start_game(&mut app);
        publish(&mut video);
        app.draw(&mut surface, size, || {}).unwrap();
        let LibrarySession::Playing(start) = &mut app.session else {
            panic!("first game frame did not start the session");
        };
        // Advance the session clock without sleeping or counting emulated frames.
        *start -= Duration::from_secs(30);
        publish(&mut video);
        app.draw(&mut surface, size, || {}).unwrap();
        if sessions == 1 {
            app.finished(Some(&mut surface));
        }
        app.close().unwrap();
        settle(&mut app);
        let next = press_play(&mut app, Button::A);
        assert_eq!(next.game.play_count(), sessions);
        let elapsed = next.game.play_time().as_secs();
        let seconds = sessions * 30;
        assert!((seconds..seconds + 5).contains(&elapsed), "{elapsed}");
    }
}

#[test]
fn android_destroy_without_terminate_persists_playtime_once_without_another_menu_poll() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    app.platform = Platform::Android;
    press_play(&mut app, Button::A);
    let mut video = start_game(&mut app);
    publish(&mut video);
    app.draw(&mut Surface::default(), (1024, 768), || {})
        .unwrap();
    let LibrarySession::Playing(start) = &mut app.session else {
        panic!("expected a successful first frame");
    };
    *start -= Duration::from_secs(30);
    // Destroy can arrive with the game still active and its surface live.
    // Mirror Host::release_surface before shutdown, with no intervening suspend.
    app.reset_graphics();
    assert!(app.playing());
    app.shutdown(Ok(())).unwrap();
    assert!(!app.playing());
    app.shutdown(Ok(())).unwrap();
    drop(app);

    let mut reopened = library_app(temp.path());
    let game = press_play(&mut reopened, Button::A).game;
    assert_eq!(game.play_count(), 1);
    let elapsed = game.play_time().as_secs();
    assert!((30..35).contains(&elapsed), "{elapsed}");
}

#[test]
fn failed_unpresented_and_direct_starts_do_not_record_the_selected_game() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    let original = press_play(&mut app, Button::A).game;
    app.start(Err("launch failed".into()));
    app.input(Event::Back);
    // A direct start can have a library selection, but no launch request.
    let mut video = start_game(&mut app);
    publish(&mut video);
    let draw = app
        .draw(&mut Surface::default(), (1024, 768), || {})
        .unwrap();
    assert!(draw.presented.is_some());
    app.close().unwrap();
    settle(&mut app);
    assert_eq!(press_play(&mut app, Button::A).game, original);
    start_game(&mut app);
    app.finished(None::<&mut Surface>);
    settle(&mut app);
    assert_eq!(press_play(&mut app, Button::A).game, original);
}

#[test]
fn shutdown_reports_display_and_finish_errors_and_consumes_backend_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    press_play(&mut app, Button::A);
    let _video = start_game(&mut app);
    app.game().unwrap().control.finish_error = Some("save failed".into());
    let error = app.shutdown(Err("display lost".into())).unwrap_err();
    assert_eq!(error.to_string(), "display lost; closing game: save failed");
    assert!(!app.playing());
    app.shutdown(Ok(())).unwrap();
}

#[test]
fn backend_failure_after_first_frame_keeps_the_launch_but_not_playtime() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = library_app(temp.path());
    press_play(&mut app, Button::A);
    let mut video = start_game(&mut app);
    publish(&mut video);
    app.draw(&mut Surface::default(), (1024, 768), || {})
        .unwrap();
    let LibrarySession::Playing(start) = &mut app.session else {
        panic!("expected a successful first frame");
    };
    *start -= Duration::from_secs(30);
    app.game().unwrap().control.finish_error = Some("worker failed".into());
    assert!(app.close().is_err());
    app.close().unwrap();
    settle(&mut app);
    let next = press_play(&mut app, Button::A);
    assert_eq!(next.game.play_count(), 1);
    assert_eq!(next.game.play_time(), Duration::ZERO);
}

#[test]
fn surface_reset_reapplies_the_selected_scale() {
    use crate::settings::{Frontend, Snapshot};
    let (mut app, _) = running_game();
    let mut surface = Surface::default();
    let mut front = Frontend::default();
    front.video.scale = Scale::Integer;
    let settings = Snapshot {
        geometry: None,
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
    assert!(app.game().unwrap().control.actions.is_empty());
}

#[test]
fn a_notice_replaces_retired_video_without_reporting_a_presentation() {
    let (mut app, mut video) = running_game();
    let mut surface = Surface::default();
    publish(&mut video);
    let size = (640, 480);
    assert!(
        app.draw(&mut surface, size, || {})
            .unwrap()
            .presented
            .is_some()
    );
    video.invalidate();
    app.game().unwrap().control.status = Some(Status {
        message: "Reset".into(),
        ..Default::default()
    });
    let mut swapped = false;
    let draw = app.draw(&mut surface, size, || swapped = true).unwrap();
    assert!(swapped);
    assert!(draw.presented.is_none());
    assert_eq!(surface.draws, 1);
    assert!(!surface.last_menu_interactive);
}

#[test]
fn game_notices_composite_a_noninteractive_overlay_over_each_publication() {
    let (mut app, mut video) = running_game();
    let mut surface = Surface::default();
    app.game().unwrap().control.status = Some(Status {
        message: "State saved".into(),
        ..Default::default()
    });
    for (i, size) in [(640, 480), (640, 480), (848, 480)].into_iter().enumerate() {
        let sampled = publish(&mut video);
        let draw = app.draw(&mut surface, size, || {}).unwrap();
        assert_eq!(draw.presented.unwrap().sampled, sampled);
        assert_eq!(surface.draws, i + 1);
        assert!(!surface.last_menu_interactive);
    }
}

#[test]
fn idle_clean_headers_wake_for_the_clock_even_without_a_battery_reader() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = library_app(dir.path());
    let mut surface = Surface::default();
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    let active = Activity::window(true, true);
    let minute_wake = |app: &mut Application<GameScreen<Recorder>>| {
        let now = Instant::now();
        let due = app
            .next_wake(now, active, WakeSources::default())
            .expect("idle header clock");
        assert!(due <= now + Duration::from_secs(60));
    };
    minute_wake(&mut app);
    app.menu.clock = Some(Instant::now());
    assert!(app.update());
    assert_eq!(app.menu.damage(), Damage::Paint);
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    minute_wake(&mut app);
    let _video = start_game(&mut app);
    assert!(
        app.next_wake(Instant::now(), active, WakeSources::default())
            .is_none()
    );
    app.input(Event::Back);
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    minute_wake(&mut app);
    app.input(Event::Back);
    assert!(
        app.next_wake(Instant::now(), active, WakeSources::default())
            .is_none()
    );
}

#[test]
fn charging_edges_wake_device_settings_without_moving_focus_or_scheduling_polls() {
    use crate::menu::{Battery, DeviceDetail, DeviceInfo};
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    app.size = (640, 480);
    app.set_device_info(DeviceInfo {
        model: "Handheld".into(),
        firmware: "OS".into(),
        library_renderer: "Vulkan",
    });
    app.input(Event::Button(Button::Start, false));
    app.input(Event::Button(Button::L, false));
    app.input(Event::Button(Button::Down, false));
    app.layout();
    let (tx, wake) = std::sync::mpsc::channel();
    app.set_waker(move || tx.send(()).unwrap());
    let mut send = app.battery_sender();
    let sample = |charging| {
        Some(Battery {
            percent: 75,
            charging,
        })
    };
    for value in [sample(true), sample(false), None, sample(true)] {
        send(value);
        send(value);
        assert_eq!(wake.try_iter().count(), 1);
        assert!(app.update());
        assert_eq!(app.menu.power.battery, value);
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::DeviceDetail(DeviceDetail::Model))
        );
        send(value);
        assert!(wake.try_recv().is_err());
        assert!(!app.update());
        assert!(app.deadline(Instant::now()).is_none());
    }
    send(sample(false));
    send(sample(true));
    assert_eq!(wake.try_iter().count(), 1);
    assert!(!app.update(), "an already reversed edge needs no paint");
    send(Some(Battery {
        percent: 101,
        charging: true,
    }));
    assert!(app.update());
    assert_eq!(app.menu.power.battery, None);
}

#[test]
fn battery_events_refresh_idle_pause_but_do_not_advance_a_game() {
    use crate::menu::Battery;
    let dir = tempfile::tempdir().unwrap();
    let mut app = library_app(dir.path());
    let mut send = app.battery_sender();
    let _video = start_game(&mut app);
    let sample = |charging| {
        Some(Battery {
            percent: 63,
            charging,
        })
    };
    send(sample(true));
    assert!(!app.update());
    app.input(Event::Back);
    let mut surface = Surface {
        capture: Some(vec![0; 640 * 480]),
        ..Default::default()
    };
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    let header = |surface: &Surface| {
        surface
            .capture
            .as_ref()
            .unwrap()
            .as_chunks::<640>()
            .0
            .iter()
            .take(50)
            .flat_map(|row| row[570..595].iter().copied())
            .collect::<Vec<_>>()
    };
    let charging = header(&surface);
    send(sample(false));
    assert!(app.update());
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    assert_ne!(charging, header(&surface));
    assert!(!app.update());
}

#[test]
fn pause_shares_the_library_battery_and_wakes_for_power_reads_only_while_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = library_app(dir.path());
    app.set_battery_reader(|| {
        Some(crate::menu::Battery {
            percent: 84,
            charging: false,
        })
    });
    let end = Instant::now() + Duration::from_secs(5);
    while app.menu.power.battery.is_none() {
        app.update();
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    let mut surface = Surface {
        capture: Some(vec![0; 640 * 480]),
        ..Default::default()
    };
    let header = |app: &mut Application<GameScreen<Recorder>>, surface: &mut Surface| {
        app.draw(surface, (640, 480), || {}).unwrap();
        // The battery sits at the far right, after the clock.
        let row = &surface.capture.as_ref().unwrap()[31 * 640 + 594..31 * 640 + 615];
        // Compare bright stroke centers, not partially covered edge pixels
        // whose brightness depends on the library or pause backdrop.
        row.iter().map(|p| p >> 11 > 22).collect::<Vec<_>>()
    };
    let expected = header(&mut app, &mut surface);
    // Two sides of the case, three lit bars and the terminal.
    assert_eq!(
        expected
            .chunk_by(|a, b| a == b)
            .filter(|run| run[0])
            .count(),
        6
    );
    let _video = start_game(&mut app);
    assert!(app.deadline(Instant::now()).is_none());
    app.input(Event::Back);
    assert_eq!(header(&mut app, &mut surface), expected);
    assert!(app.deadline(Instant::now()).is_some());
    app.input(Event::Back);
    assert!(app.deadline(Instant::now()).is_none());
}

// Isolate frontend scheduling and presentation decisions, not rendering,
// emulation or display timing. Compare release builds on the same host.
#[test]
#[ignore = "manual frontend overhead benchmark"]
fn gameplay_ui_cost() {
    use std::hint::black_box;
    fn measure(name: &str, count: u32, mut turn: impl FnMut()) {
        for _ in 0..100 {
            turn();
        }
        let mut samples = [0.; 9];
        for sample in &mut samples {
            let start = Instant::now();
            for _ in 0..count {
                turn();
            }
            *sample = start.elapsed().as_nanos() as f64 / count as f64;
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("{name}: {:.1} ns/turn", samples[4]);
    }

    let (mut app, mut video) = running_game();
    let mut surface = Surface::default();
    let active = Activity::window(true, true);
    let size = (640, 480);
    measure("game idle", 50_000, || {
        black_box(app.update());
        black_box(app.next_wake(Instant::now(), active, WakeSources::default()));
    });
    measure("active publication", 25_000, || {
        publish(&mut video);
        black_box(app.draw(&mut surface, size, || {}).unwrap());
    });
    assert!(surface.video_draws >= 225_000);
    app.input(Event::Back);
    measure("paused redraw", 5000, || {
        black_box(app.draw(&mut surface, size, || {}).unwrap());
    });
    assert!(surface.last_menu_interactive);
    measure("paused selection", 200, || {
        for key in [Key::Down, Key::Up] {
            app.game().unwrap().key(key, false);
            black_box(app.draw(&mut surface, size, || {}).unwrap());
        }
    });
}

#[test]
fn repeated_returns_drop_pause_snapshots_and_game_deadlines() {
    let home = tempfile::tempdir().unwrap();
    let mut app = library_app(home.path());
    let mut surface = Surface::default();
    for _ in 0..8 {
        let _launch = press_play(&mut app, Button::A);
        let _video = start_game(&mut app);
        let snapshot = Arc::new(crate::settings::Snapshot {
            geometry: None,
            disc: None,
            front: Default::default(),
            game: false,
            options: vec![],
            categories: vec![],
            descriptors: vec![],
        });
        let retained = Arc::downgrade(&snapshot);
        app.game().unwrap().control.status = Some(Status {
            settings: Some(snapshot),
            message: "Saved".into(),
            ..Default::default()
        });
        app.input(Event::Back);
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        assert!(app.game().unwrap().menu_open());
        assert!(app.game().unwrap().deadline().is_some());
        assert!(retained.upgrade().is_some());
        app.finished(Some(&mut surface));
        assert!(retained.upgrade().is_none());
        assert!(app.playable());
        let now = Instant::now();
        assert_eq!(app.deadline(now), app.menu.deadline_at(now));
    }
}

#[test]
fn clean_selection_is_instant_while_paused() {
    let (mut app, _video) = running_game();
    let mut surface = Surface::default();
    app.input(Event::Back);
    app.draw(&mut surface, (640, 480), || {}).unwrap();
    assert!(app.game().unwrap().menu_open());
    for (key, repeat) in [(Key::Down, false), (Key::Up, true)] {
        app.game().unwrap().key(key, repeat);
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        assert_eq!(app.deadline(Instant::now()), None);
    }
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
    assert!(app.deadline(Instant::now()).is_none());
    app.input(Event::Back);
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    app.input(Event::Back);
    app.draw(&mut surface, (1024, 768), || {}).unwrap();
    assert_eq!(
        app.game().unwrap().control.labels,
        [Some("Muted".into()), None, Some("Muted".into())]
    );
}

#[test]
fn menu_reset_waits_for_the_worker_on_every_host() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let (_video, frames) = frame_channel();
        let mut screen =
            GameScreen::new(platform, "Test".into(), frames, None, Recorder::default());
        let mut surface = Surface::default();
        let size = (640, 480);
        let mut request_reset = |screen: &mut GameScreen<Recorder>| {
            screen.key(Key::Toggle, false);
            screen.draw(&mut surface, size, || {}).unwrap();
            for key in [Key::Last, Key::Up, Key::Accept, Key::Accept] {
                screen.key(key, false);
            }
        };
        request_reset(&mut screen);
        assert!(screen.menu_open());
        assert_eq!(screen.control.paused, [true]);
        let [Command::ResetFromMenu(first)] = screen.control.actions[..] else {
            panic!("expected a menu reset");
        };

        // A reply from a previous pause must not close the new one.
        screen.key(Key::Toggle, false);
        request_reset(&mut screen);
        let Command::ResetFromMenu(current) = screen.control.actions[1] else {
            panic!("expected a second menu reset");
        };
        screen.control.status = Some(Status {
            menu_reset: Some(first),
            ..Status::default()
        });
        screen.draw(&mut surface, size, || {}).unwrap();
        assert!(screen.menu_open());
        assert_eq!(screen.control.paused, [true, false, true]);

        screen.control.status = Some(Status {
            menu_reset: Some(current),
            ..Status::default()
        });
        screen.draw(&mut surface, size, || {}).unwrap();
        assert!(!screen.menu_open());
        assert_eq!(screen.control.paused, [true, false, true, false]);
    }
}

#[test]
fn menu_load_resumes_only_after_success_on_every_host() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let (_video, frames) = frame_channel();
        let mut screen =
            GameScreen::new(platform, "Test".into(), frames, None, Recorder::default());
        let mut surface = Surface::default();
        let size = (640, 480);
        screen.key(Key::Toggle, false);
        screen.draw(&mut surface, size, || {}).unwrap();
        for key in [Key::Down, Key::Down, Key::Accept] {
            screen.key(key, false);
        }
        let [Command::Preview, Command::LoadFromMenu(first)] = screen.control.actions[..] else {
            panic!("expected a preview and menu load");
        };
        screen.control.status = Some(Status {
            menu_load: Some(first),
            message: "Load failed slot 0".into(),
            ..Status::default()
        });
        screen.draw(&mut surface, size, || {}).unwrap();
        assert!(screen.menu_open());
        assert_eq!(screen.control.paused, [true]);

        // An unrelated load notice isn't a successful retry.
        screen.control.status = Some(Status {
            loaded: true,
            ..Status::default()
        });
        screen.draw(&mut surface, size, || {}).unwrap();
        assert!(screen.menu_open());

        screen.key(Key::Accept, false);
        let Command::LoadFromMenu(retry) = screen.control.actions[2] else {
            panic!("expected another menu load");
        };
        assert_ne!(first, retry);
        assert!(screen.menu_open());
        screen.control.status = Some(Status {
            menu_load: Some(retry),
            loaded: true,
            ..Status::default()
        });
        screen.draw(&mut surface, size, || {}).unwrap();
        assert!(!screen.menu_open());
        assert_eq!(screen.control.paused, [true, false]);
    }
}

#[test]
fn unrelated_load_notice_keeps_shortcuts_blocked_until_explicit_resume() {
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
    assert!(screen.menu_open());
    assert_eq!(screen.control.paused, [true]);
    screen.key(Key::Back, false);
    assert_eq!(screen.control.paused, [true, false]);
    screen
        .control
        .inputs
        .push_back(Input::Shortcut(Command::ToggleFast));
    screen.process_input();
    assert_eq!(screen.control.actions, [Command::Mute, Command::ToggleFast]);
}

#[test]
fn interactive_hosts_finish_before_presenting_a_pending_frame() {
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let mut app = Application::new(platform, Menu::default());
        let mut video = start_game(&mut app);
        publish(&mut video);
        let mut surface = Surface::default();
        assert!(!app.finish_if_ready(Some(&mut surface), |_| false));
        assert!(!surface.cleared);
        assert!(app.finish_if_ready(Some(&mut surface), |_| true));
        assert!(!app.finish_if_ready(Some(&mut surface), |_| panic!("already joined")));
        app.update();
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        assert!(surface.cleared);
        assert_eq!(surface.video_draws, 0);
        assert_eq!(surface.draws, 1);
    }
}

#[test]
fn interactive_hosts_keep_the_return_barrier_until_an_active_sample() {
    let now = Instant::now();
    let mut held = Pad::default();
    held.buttons[Button::A as usize] = true;
    let active = Activity::window(true, true);
    for platform in [
        Platform::Desktop,
        Platform::Android,
        Platform::TrimuiBrick,
        Platform::Handheld,
        Platform::MiyooMini,
    ] {
        let mut app = Application::new(platform, Menu::default());
        let _video = start_game(&mut app);
        app.set_activity(Activity::window(false, true));
        assert!(app.reset_event_input(|_, pad| pad == Pad::default()));
        assert!(app.finish_if_ready(None::<&mut Surface>, |_| true));
        for inactive in [
            Activity::window(false, true),
            Activity {
                surface_ready: false,
                ..active
            },
        ] {
            app.set_activity(inactive);
            assert!(!app.reset_event_input(|_, _| panic!("no game")));
            assert!(!app.sample_pad(now, inactive, false));
            assert!(!app.sample_pad(now, inactive, true));
        }
        app.set_activity(active);
        assert!(app.poll(now, held).is_none());
        assert!(app.sample_pad(now, active, false));
        assert!(app.poll(now, Pad::default()).is_none());
        assert!(matches!(
            app.poll(now, held),
            Some(Event::Button(Button::A, false))
        ));
    }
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

#[test]
fn clean_swipes_page_from_visible_edges_without_activating_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Library");
    std::fs::create_dir_all(root.join("pulse")).unwrap();
    for i in 0..40 {
        std::fs::write(root.join(format!("pulse/{i:02}.pulse")), []).unwrap();
    }
    let menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().into(),
        true,
        &["pulse"],
    );
    let mut app: Application<GameScreen<Recorder>> = Application::new(Platform::Android, menu);
    settle(&mut app);
    app.size = (640, 480);
    open_first_system(&mut app);
    app.layout();
    let page = (0..480)
        .filter_map(|y| match app.frame.as_ref()?.hit_test(320., y as f32)? {
            Message::Browse(i) => Some(i + 1),
            _ => None,
        })
        .max()
        .unwrap();
    // Both ends of a horizontal drag can fall on the very same launch target.
    for (down, x) in [(true, 320.), (false, 220.)] {
        assert!(matches!(
            app.frame.as_ref().unwrap().hit_test(x, 150.),
            Some(Message::Browse(_))
        ));
        assert!(app.input(Event::Pointer { down, x, y: 150. }).is_none());
    }
    let mut swipe = |start, end| {
        for (down, y) in [(true, start), (false, end)] {
            assert!(app.input(Event::Pointer { down, x: 320., y }).is_none());
        }
        app.layout();
        app.frame.as_ref().unwrap().confirm().copied()
    };
    assert_eq!(swipe(320., 150.), Some(Message::Browse(page * 2 - 1)));
    assert_eq!(swipe(150., 320.), Some(Message::Browse(0)));
}

#[test]
fn credit_rows_open_individual_notices_and_swipes_do_not_launch_the_browser() {
    for platform in [Platform::Android, Platform::Desktop] {
        let mut app: Application<GameScreen<Recorder>> =
            Application::new(platform, Menu::default());
        app.size = (640, 480);
        app.menu.apply(Message::Settings);
        app.menu.apply(Message::AppTab(2));
        app.input(Event::Button(Button::A, false));
        app.layout();
        let mut renderer = retroflux_ui::SoftwareRenderer::default();
        let mut pixels = |app: &mut Application<GameScreen<Recorder>>| {
            app.layout();
            renderer
                .draw_overlay(&mut app.ui, app.frame.as_ref().unwrap())
                .unwrap()
        };
        let list = pixels(&mut app);
        let row = Message::License(1);
        let y = (0..480)
            .find(|y| app.frame.as_ref().unwrap().hit_test(320., *y as f32) == Some(&row))
            .unwrap() as f32;
        for down in [true, false] {
            assert!(app.input(Event::Pointer { down, x: 320., y }).is_none());
        }
        let notice = pixels(&mut app);
        assert!(list != notice);
        let frame = app.frame.as_ref().unwrap();
        let (x, y) = (0..480)
            .flat_map(|y| (0..640).map(move |x| (x as f32, y as f32)))
            .find(|&(x, y)| frame.hit_test(x, y) == Some(&Message::OpenSource))
            .unwrap();
        app.input(Event::Pointer { down: true, x, y });
        assert!(matches!(
            app.input(Event::Pointer { down: false, x, y }),
            Some(Request::OpenSource("https://github.com/libretro/a5200"))
        ));

        assert!(matches!(
            app.input(Event::Button(Button::A, false)),
            Some(Request::OpenSource("https://github.com/libretro/a5200"))
        ));
        for (down, y) in [(true, 320.), (false, 150.)] {
            assert!(app.input(Event::Pointer { down, x: 320., y }).is_none());
        }
        let next = pixels(&mut app);
        assert!(notice != next, "swiping the document should page it");
        app.input(Event::First);
        // Compare below the live clock.
        assert!(notice[640 * 64 * 4..] == pixels(&mut app)[640 * 64 * 4..]);
        app.input(Event::Back);
        app.layout();
        assert_eq!(app.frame.as_ref().unwrap().confirm(), Some(&row));
        app.input(Event::Back);
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::Licenses)
        );
    }
}

#[test]
fn clean_swipes_page_the_size_picker_without_applying_zoom() {
    let mut app: Application<GameScreen<Recorder>> =
        Application::new(Platform::Android, Menu::default());
    app.menu.apply(Message::Settings);
    app.menu.apply(Message::Sizes);
    app.size = (640, 480);
    app.layout();
    for (down, y) in [(true, 320.), (false, 150.)] {
        app.input(Event::Pointer { down, x: 320., y });
    }
    app.layout();
    assert_eq!(app.menu.percent(), 100);
    assert_eq!(
        app.frame.as_ref().unwrap().confirm(),
        Some(&Message::Zoom(125))
    );
}

#[test]
fn entering_device_settings_refreshes_confirmed_levels_without_writing() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    let (tx, requests) = std::sync::mpsc::channel();
    let panel = tx.clone();
    app.set_live_brightness_provider(move |value| {
        panel.send(("panel", value)).unwrap();
        Some((7, 10))
    });
    app.set_live_speaker_volume_provider(move |value| {
        tx.send(("speaker", value)).unwrap();
        Some((4, 30, false))
    });
    let end = Instant::now() + Duration::from_secs(2);
    while app.deadline(Instant::now()).is_some() {
        app.update();
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(requests.try_iter().count(), 2);
    app.size = (640, 480);
    app.input(Event::Button(Button::Start, false));
    app.input(Event::Button(Button::L, false));
    finish_device_updates(&mut app, Message::Brightness);
    app.input(Event::Button(Button::Down, false));
    app.layout();
    let mut reads: Vec<_> = requests.try_iter().collect();
    reads.sort();
    assert_eq!(reads, [("panel", None), ("speaker", None)]);
}

#[test]
fn device_information_needs_no_write_grant_and_retains_focus_across_refreshes() {
    use crate::menu::{DeviceDetail, DeviceInfo};
    let details = |library_renderer| DeviceInfo {
        model: "Example handheld".into(),
        firmware: "Example OS".into(),
        library_renderer,
    };
    for platform in [Platform::Desktop, Platform::Handheld] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        app.size = (640, 480);
        app.set_device_info(details("First"));
        let button = |b| Event::Button(b, false);
        app.input(button(Button::Start));
        app.input(button(Button::L));
        for detail in [
            DeviceDetail::Battery,
            DeviceDetail::Model,
            DeviceDetail::Firmware,
            DeviceDetail::Renderer,
        ] {
            for key in [Button::Left, Button::Right, Button::X, Button::A] {
                assert!(app.input(button(key)).is_none());
                app.layout();
                assert_eq!(
                    app.frame.as_ref().unwrap().confirm(),
                    Some(&Message::DeviceDetail(detail))
                );
            }
            app.input(button(Button::Down));
        }
        app.layout();
        tap_device_row(&mut app, Message::DeviceDetail(DeviceDetail::Renderer));
        app.set_device_info(details("Fallback"));
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::DeviceDetail(DeviceDetail::Renderer))
        );
        assert!(app.deadline(Instant::now()).is_none());
        app.input(button(Button::B));
        assert!(!app.can_go_back());
    }
}

#[test]
fn device_details_do_not_adjust_the_control_above_them() {
    use crate::menu::{DeviceDetail, DeviceInfo};
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    app.size = (640, 480);
    app.set_brightness_provider(|_| Some((7, 10)));
    app.set_device_info(DeviceInfo {
        model: "Example".into(),
        firmware: "System".into(),
        library_renderer: "Renderer",
    });
    for button in [Button::Start, Button::L] {
        app.input(Event::Button(button, false));
    }
    finish_device_updates(&mut app, Message::Brightness);
    for button in [
        Button::Down,
        Button::Left,
        Button::Right,
        Button::A,
        Button::X,
    ] {
        app.input(Event::Button(button, false));
    }
    assert!(app.deadline(Instant::now()).is_none());
    app.layout();
    assert_eq!(
        app.frame.as_ref().unwrap().confirm(),
        Some(&Message::DeviceDetail(DeviceDetail::Battery))
    );
}

#[test]
fn device_keys_suppress_conflicts_duplicates_and_chord_menu_releases() {
    use DeviceKey::{Menu as Modifier, VolumeDown, VolumeUp};
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Desktop, Menu::default());
    app.set_speaker_volume_provider(|_| Some((3, 6, true)));
    for (key, down) in [
        (VolumeUp, true),
        (VolumeDown, true),
        (VolumeUp, false),
        (VolumeDown, false),
        (Modifier, true),
        (VolumeDown, true),
        (VolumeDown, false),
        (Modifier, false),
        (Modifier, false),
        (Modifier, true),
        (Modifier, true),
    ] {
        assert_eq!(app.device_key(key, down), DeviceResponse::None);
    }
    assert_eq!(app.device_key(Modifier, false), DeviceResponse::Menu);
    assert_eq!(app.device_key(Modifier, false), DeviceResponse::None);
}

#[test]
fn device_notice_replaces_the_status_area_then_returns_it_to_the_battery() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    app.set_brightness_provider(|_| Some((10, 10)));
    let mut surface = Surface {
        capture: Some(vec![0; 640 * 480]),
        ..Default::default()
    };
    let mut status = |app: &mut Application<GameScreen<Recorder>>, battery| {
        app.menu.power.battery = battery;
        surface.capture.as_mut().unwrap().fill(0);
        app.menu.repaint();
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        surface.capture.as_ref().unwrap()[..640 * 64].to_vec()
    };
    let full = Some(crate::menu::Battery {
        percent: 100,
        charging: false,
    });
    app.device_key(DeviceKey::Menu, true);
    app.device_key(DeviceKey::VolumeUp, true);
    app.device_key(DeviceKey::VolumeUp, false);
    app.device_key(DeviceKey::Menu, false);
    let shown = status(&mut app, full);
    assert!(
        shown == status(&mut app, None),
        "battery visible behind notification"
    );
    app.menu.device_notice.as_mut().unwrap().1 = Instant::now();
    assert!(app.update());
    let restored = status(&mut app, full);
    assert!(restored != shown && restored != status(&mut app, None));

    app.set_live_speaker_volume_provider(|_| Some((3, 5, false)));
    let _video = start_game(&mut app);
    app.input(Event::Back);
    app.device_key(DeviceKey::VolumeUp, true);
    app.device_key(DeviceKey::VolumeUp, false);
    let shown = status(&mut app, full);
    assert!(shown == status(&mut app, None), "pause battery under toast");
    app.menu.device_notice.as_mut().unwrap().1 = Instant::now();
    assert!(app.update());
    let restored = status(&mut app, full);
    assert!(restored != shown && restored != status(&mut app, None));
}

#[test]
fn device_keys_share_confirmed_rows_without_changing_focus() {
    use DeviceKey::{Menu as Modifier, VolumeDown, VolumeUp};
    for platform in [Platform::Desktop, Platform::Handheld] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        app.size = (640, 480);
        let (tx, volume) = std::sync::mpsc::channel();
        app.set_speaker_volume_provider(move |level| {
            tx.send(level).unwrap();
            Some((level.unwrap_or(2), 6, true))
        });
        let (tx, panel) = std::sync::mpsc::channel();
        app.set_brightness_provider(move |level| {
            tx.send(level).unwrap();
            Some((level.unwrap_or(10), 10))
        });
        app.input(Event::Button(Button::Start, false));
        app.input(Event::Button(Button::L, false));
        finish_device_updates(&mut app, Message::Brightness);
        assert_eq!(app.device_key(VolumeUp, true), DeviceResponse::None);
        assert_eq!(app.device_key(VolumeUp, false), DeviceResponse::Redraw);
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::Brightness)
        );
        let end = Instant::now() + Duration::from_secs(2);
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert_eq!(volume.try_iter().collect::<Vec<_>>(), [None, Some(3)]);
        app.input(Event::Button(Button::Down, false));
        app.input(Event::Button(Button::Left, false));
        assert_eq!(
            volume.recv_timeout(Duration::from_secs(2)).unwrap(),
            Some(2)
        );
        for (key, down) in [(VolumeDown, true), (Modifier, true), (Modifier, false)] {
            assert_eq!(app.device_key(key, down), DeviceResponse::None);
        }
        assert_eq!(app.device_key(VolumeDown, false), DeviceResponse::Redraw);
        assert_eq!(panel.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        assert_eq!(panel.recv_timeout(Duration::from_secs(2)).unwrap(), Some(9));
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::SpeakerVolume)
        );
    }
}

#[test]
fn live_brightness_shows_confirmed_steps_without_volume_or_game_commands() {
    use DeviceKey::{Menu as Modifier, VolumeDown, VolumeUp};
    for platform in [Platform::Desktop, Platform::Handheld] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        let (tx, panel) = std::sync::mpsc::channel();
        app.set_live_brightness_provider(move |level| {
            tx.send(level).unwrap();
            Some((if level.is_some() { 6 } else { 4 }, 10))
        });
        let _video = start_game(&mut app);
        let wait = |app: &mut Application<GameScreen<Recorder>>| {
            assert!(app.deadline(Instant::now()).is_some());
            let end = Instant::now() + Duration::from_secs(2);
            while !app.update() {
                assert!(Instant::now() < end);
                std::thread::yield_now();
            }
        };
        wait(&mut app);
        for (key, down) in [(VolumeUp, true), (Modifier, true), (Modifier, false)] {
            assert_eq!(app.device_key(key, down), DeviceResponse::None);
        }
        assert_eq!(app.device_key(VolumeUp, false), DeviceResponse::Redraw);
        wait(&mut app);
        assert_eq!(panel.try_iter().collect::<Vec<_>>(), [None, Some(5)]);
        let mut surface = Surface::default();
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        let control = &app.game().unwrap().control;
        let label = control.labels.last().unwrap().as_deref().unwrap();
        assert_eq!(label, "Brightness: 6 / 10");
        assert_eq!(
            crate::ui::toast_icon(label),
            retroflux_ui::clean::Icon::Display
        );
        assert!(control.actions.is_empty() && control.paused.is_empty());
        app.menu.device_notice.as_mut().unwrap().1 = Instant::now();
        assert!(app.update());
        app.draw(&mut surface, (640, 480), || {}).unwrap();
        assert!(app.game().unwrap().control.labels.last().unwrap().is_none());
        assert!(app.deadline(Instant::now()).is_none());
        app.device_key(VolumeDown, true);
        assert_eq!(app.device_key(VolumeDown, false), DeviceResponse::None);
    }
}

#[test]
fn live_volume_does_not_grant_brightness_or_receive_chords() {
    use DeviceKey::{Menu as Modifier, VolumeDown};
    for library_only in [false, true] {
        let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
        if library_only {
            app.set_brightness_provider(|_| Some((4, 10)));
        }
        app.set_live_speaker_volume_provider(|_| Some((2, 5, false)));
        let _video = start_game(&mut app);
        for (key, down) in [
            (Modifier, true),
            (VolumeDown, true),
            (VolumeDown, false),
            (Modifier, false),
        ] {
            assert_eq!(app.device_key(key, down), DeviceResponse::None);
        }
        assert!(app.menu.device_notice.is_none());
    }
}

#[test]
fn live_volume_shows_readback_in_game_then_restores_the_worker_indicator() {
    for platform in [Platform::Desktop, Platform::Handheld] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        let (tx, volume) = std::sync::mpsc::channel();
        app.set_live_speaker_volume_provider(move |level| {
            tx.send(level).unwrap();
            Some((if level.is_some() { 4 } else { 2 }, 5, false))
        });
        let end = Instant::now() + Duration::from_secs(2);
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        let _video = start_game(&mut app);
        let mut surface = Surface::default();
        let draw = |app: &mut Application<GameScreen<Recorder>>, surface: &mut Surface| {
            app.draw(surface, (640, 480), || {}).unwrap();
            app.game().unwrap().control.labels.last().cloned().flatten()
        };
        app.game().unwrap().control.status = Some(Status {
            indicator: Some("Fast forward"),
            ..Status::default()
        });
        assert_eq!(
            draw(&mut app, &mut surface).as_deref(),
            Some("Fast forward")
        );
        let press = |app: &mut Application<GameScreen<Recorder>>| {
            app.device_key(DeviceKey::VolumeUp, true);
            app.device_key(DeviceKey::VolumeUp, false)
        };
        app.set_activity(Activity::window(false, false));
        assert_eq!(press(&mut app), DeviceResponse::None);
        app.set_activity(Activity::window(true, true));
        assert_eq!(press(&mut app), DeviceResponse::Redraw);
        assert!(app.deadline(Instant::now()).is_some());
        assert_eq!(
            draw(&mut app, &mut surface).as_deref(),
            Some("Speaker volume: 40%")
        );
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert_eq!(
            draw(&mut app, &mut surface).as_deref(),
            Some("Speaker volume: 80%")
        );
        assert_eq!(volume.try_iter().collect::<Vec<_>>(), [None, Some(3)]);
        app.menu.device_notice.as_mut().unwrap().1 = Instant::now();
        assert!(app.update());
        assert_eq!(
            draw(&mut app, &mut surface).as_deref(),
            Some("Fast forward")
        );
        assert!(app.deadline(Instant::now()).is_none());
    }
}

#[test]
fn device_keys_cannot_write_during_play_or_carry_across_activity_changes() {
    use DeviceKey::{VolumeDown, VolumeUp};
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    app.size = (640, 480);
    let (tx, volume) = std::sync::mpsc::channel();
    app.set_speaker_volume_provider(move |level| {
        tx.send(level).unwrap();
        Some((2, 6, true))
    });
    app.input(Event::Button(Button::Start, false));
    app.input(Event::Button(Button::L, false));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    app.device_key(VolumeUp, true);
    app.set_activity(Activity::window(false, false));
    app.set_activity(Activity::window(true, true));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    assert_eq!(app.device_key(VolumeUp, false), DeviceResponse::None);
    let _frames = start_game(&mut app);
    app.device_key(VolumeUp, true);
    assert_eq!(app.device_key(VolumeUp, false), DeviceResponse::None);
    app.device_key(VolumeDown, true);
    app.close().unwrap();
    assert_eq!(app.device_key(VolumeDown, false), DeviceResponse::None);
    finish_device_updates(&mut app, Message::SpeakerVolume);
    // Startup, foreground and return to Device are reads, never writes.
    assert_eq!(volume.try_iter().collect::<Vec<_>>(), [None, None, None]);
}

#[test]
fn brightness_is_opt_in_and_updates_the_focused_device_row_off_thread() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Desktop, Menu::default());
    app.size = (640, 480);
    let button = |button| Event::Button(button, false);
    app.input(button(Button::Start));
    app.input(button(Button::L));
    app.layout();
    assert_eq!(
        app.frame.as_ref().unwrap().confirm(),
        Some(&Message::Licenses)
    );
    assert!(app.deadline(Instant::now()).is_none());

    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let caller = std::thread::current().id();
    let replies = std::sync::Mutex::new(
        [
            Some((8, 10)),
            Some((10, 10)), // Confirmed value differs from the request.
            None,
            Some((7, 10)),
        ]
        .into_iter(),
    );
    app.set_brightness_provider(move |request| {
        assert_ne!(caller, std::thread::current().id());
        tx.send(request).unwrap();
        replies.lock().unwrap().next().unwrap()
    });
    app.size = (640, 480);
    app.input(button(Button::Start));
    app.input(button(Button::L));
    let finish = |app: &mut Application<GameScreen<Recorder>>, expected| {
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::Brightness)
        );
        assert!(app.deadline(Instant::now()).is_some());
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
        let end = Instant::now() + Duration::from_secs(2);
        while !app.update() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert_eq!(app.menu.damage(), Damage::Paint);
        assert!(app.deadline(Instant::now()).is_none());
        app.layout();
        assert_eq!(
            app.frame.as_ref().unwrap().confirm(),
            Some(&Message::Brightness)
        );
    };
    app.input(button(Button::Left)); // The initial read has not been processed.
    finish(&mut app, None);
    app.input(button(Button::X));
    assert!(app.deadline(Instant::now()).is_none());
    app.input(button(Button::Right));
    app.layout();
    tap_device_row(&mut app, Message::Step(0, false)); // Keep arrows visible, but don't queue.
    app.input(button(Button::Left)); // No second request while applying.
    finish(&mut app, Some(9));
    app.input(button(Button::Right));
    assert!(app.deadline(Instant::now()).is_none());

    tap_device_row(&mut app, Message::Step(0, false));
    finish(&mut app, Some(9));
    app.input(button(Button::Left)); // A failed write must not reuse the old level.
    assert!(app.deadline(Instant::now()).is_none());
    app.input(button(Button::A));
    finish(&mut app, None);
}

fn tap_device_row(app: &mut Application<GameScreen<Recorder>>, action: Message) {
    let frame = app.frame.as_ref().unwrap();
    let (x, y) = (0..480)
        .step_by(4)
        .flat_map(|y| (0..640).step_by(4).map(move |x| (x as f32, y as f32)))
        .find(|&(x, y)| frame.hit_test(x, y) == Some(&action))
        .unwrap();
    for down in [true, false] {
        app.input(Event::Pointer { down, x, y });
    }
}

fn finish_device_updates(app: &mut Application<GameScreen<Recorder>>, focus: Message) {
    assert!(app.deadline(Instant::now()).is_some());
    let end = Instant::now() + Duration::from_secs(2);
    while app.deadline(Instant::now()).is_some() {
        app.update();
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    app.layout();
    assert_eq!(app.frame.as_ref().unwrap().confirm(), Some(&focus));
}

#[test]
fn speaker_volume_alone_wraps_to_device_and_retries_invalid_writes_by_reading() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Desktop, Menu::default());
    let (tx, rx) = std::sync::mpsc::channel();
    app.set_speaker_volume_provider(move |request| {
        tx.send(request).unwrap();
        match request {
            None => Some((2, 6, true)),
            Some(_) => Some((7, 6, false)),
        }
    });
    app.size = (640, 480);
    let button = |button| Event::Button(button, false);
    app.input(button(Button::Start));
    app.input(button(Button::L));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    app.input(button(Button::A));
    app.input(button(Button::X));
    assert!(app.deadline(Instant::now()).is_none());
    app.input(button(Button::Right));
    app.input(button(Button::Right));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    app.input(button(Button::Left));
    assert!(app.deadline(Instant::now()).is_none());
    app.input(button(Button::A));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [None, Some(3), None]);
}

#[test]
fn device_rows_keep_focus_and_step_independently_across_a_brightness_failure() {
    let mut app = Application::<GameScreen<Recorder>>::new(Platform::Handheld, Menu::default());
    let (tx, volume) = std::sync::mpsc::channel();
    app.set_speaker_volume_provider(move |request| {
        tx.send(request).unwrap();
        Some((request.unwrap_or(2), 6, true))
    });
    let (tx, brightness) = std::sync::mpsc::channel();
    app.set_brightness_provider(move |request| {
        tx.send(request).unwrap();
        request.is_none().then_some((8, 10))
    });
    app.size = (640, 480);
    let button = |button| Event::Button(button, false);
    app.input(button(Button::Start));
    app.input(button(Button::L));
    finish_device_updates(&mut app, Message::Brightness);
    app.input(button(Button::Right));
    app.input(button(Button::Down));
    app.input(button(Button::Left));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    app.input(button(Button::Up));
    app.layout();
    assert_eq!(
        app.frame.as_ref().unwrap().confirm(),
        Some(&Message::Brightness)
    );
    tap_device_row(&mut app, Message::Step(1, true));
    finish_device_updates(&mut app, Message::SpeakerVolume);
    assert_eq!(brightness.try_iter().collect::<Vec<_>>(), [None, Some(9)]);
    assert_eq!(
        volume.try_iter().collect::<Vec<_>>(),
        [None, Some(1), Some(2)]
    );
}

#[test]
fn battery_warning_survives_launch_and_pause_then_expires_without_device_controls() {
    for platform in [Platform::Desktop, Platform::Handheld] {
        let mut app = Application::<GameScreen<Recorder>>::new(platform, Menu::default());
        let mut surface = Surface {
            capture: Some(vec![0; 640 * 480]),
            ..Default::default()
        };
        let mut draw = |app: &mut Application<GameScreen<Recorder>>| {
            surface.capture.as_mut().unwrap().fill(0);
            app.draw(&mut surface, (640, 480), || {}).unwrap();
            surface.capture.as_ref().unwrap()[..640 * 115].to_vec()
        };
        draw(&mut app);
        app.warn_low_battery(23, false);
        let library = draw(&mut app);
        let start = Instant::now();
        app.warn_low_battery(0, false);
        let end = app.deadline(Instant::now()).unwrap();
        assert!(
            (start + Duration::from_secs(4)..=Instant::now() + Duration::from_secs(4))
                .contains(&end)
        );
        assert!(draw(&mut app) != library);
        let _video = start_game(&mut app);
        draw(&mut app);
        assert_eq!(app.deadline(Instant::now()), Some(end));
        assert_eq!(
            app.game()
                .unwrap()
                .control
                .labels
                .last()
                .unwrap()
                .as_deref(),
            Some("Low battery: 0%. Plug in.")
        );
        app.warn_low_battery(100, true);
        draw(&mut app);
        let control = &app.game().unwrap().control;
        assert_eq!(
            control.labels.last().unwrap().as_deref(),
            Some("Battery 100%. Plug in now to avoid shutdown.")
        );
        assert!(control.paused.is_empty() && control.actions.is_empty());
        app.input(Event::Back);
        let warned = draw(&mut app);
        app.warn_low_battery(42, true);
        assert!(draw(&mut app) != warned);
        app.menu.power.warning.as_mut().unwrap().1 = Instant::now();
        assert!(app.update());
        assert!(draw(&mut app) != warned);
        assert!(app.deadline(Instant::now()).is_none());
        let game = app.game().unwrap();
        assert!(game.menu_open() && game.control.actions.is_empty());
        assert_eq!(game.control.paused, [true]);
    }
}

#[test]
fn poll_only_playback_retains_the_edge_without_a_transport() {
    let (app, _video) = running_game();
    let playback = app.playback_waker();
    playback();
    playback();
    assert!(app.take_playback_notice());
    assert!(!app.take_playback_notice());
}

#[test]
fn merged_wakes_keep_one_playback_edge_and_never_repaint_for_a_library_notice() {
    // A one-slot transport like Miyoo's, including an update queued before launch.
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut app = Application::new(Platform::MiyooMini, Menu::default());
    app.set_waker(move || {
        let _ = tx.try_send(());
    });
    let library = app.menu.wake.clone().unwrap();
    let playback = app.playback_waker();
    library();
    let _video = start_game(&mut app);
    rx.try_recv().unwrap();
    assert!(!app.take_playback_notice());
    assert!(!app.update());

    library();
    playback();
    rx.try_recv().unwrap();
    playback();
    assert!(
        rx.try_recv().is_err(),
        "a stalled owner needs only one wake"
    );
    assert!(app.take_playback_notice());
    assert!(!app.take_playback_notice());
    playback();
    rx.try_recv().unwrap();
    app.close().unwrap();
    let _next = start_game(&mut app);
    assert!(
        !app.take_playback_notice(),
        "the joined worker left no edge"
    );
    playback();
    rx.try_recv().unwrap();
    assert!(app.take_playback_notice());
}

#[test]
fn expired_game_timers_request_paint_only_while_interactive() {
    let (mut app, _video) = running_game();
    let now = Instant::now();
    app.game()
        .unwrap()
        .confirm_reset(now - Duration::from_secs(3));
    let active = Activity::window(true, true);
    let inactive = Activity::window(false, true);
    let mut sources = WakeSources::default();
    assert_eq!(app.next_wake(now, active, sources), Some(now));
    sources.draw_queued = true;
    assert_eq!(app.next_wake(now, active, sources), None);
    sources.poll_pad = true;
    assert_eq!(
        app.next_wake(now, active, sources),
        Some(now + Duration::from_nanos(16_666_666))
    );
    let repeat = now + Duration::from_micros(8333);
    app.game().unwrap().control.repeat = Some(repeat);
    assert!(!app.sample_pad(now, active, false));
    assert!(app.sample_pad(repeat, active, false));
    assert!(!app.sample_pad(repeat, inactive, true));
    assert_eq!(app.next_wake(now, active, sources), Some(repeat));
    sources.draw_queued = false;
    assert_eq!(app.next_wake(now, active, sources), Some(now));
    assert_eq!(app.next_wake(now, inactive, sources), None);
    sources.retry_draw = true;
    assert_eq!(
        app.next_wake(now, inactive, sources),
        Some(now + Duration::from_millis(16))
    );
    app.set_activity(inactive);
    assert!(!app.update());
    app.set_activity(Activity::window(true, true));
    assert!(app.update());
    app.draw(&mut Surface::default(), (640, 480), || {})
        .unwrap();
    assert!(!app.update());
}
