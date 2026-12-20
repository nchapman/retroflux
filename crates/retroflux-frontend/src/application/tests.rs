use super::*;
use crate::{Command, Library, Status, pad};
use retroflux_video::frame_channel;

// Exercise the actual browser, layout, input routing and pause menu with
// no window, sound device or emulator worker.
#[derive(Default)]
struct Surface {
    draws: usize,
    cleared: bool,
}

impl Presentation for Surface {
    fn clear_frame(&mut self) {
        self.cleared = true;
    }
    fn set_scale(&mut self, _: retroflux_video::Scale) {}
    fn set_scanlines(&mut self, _: bool) -> AppResult<()> {
        Ok(())
    }
    fn set_notification(&mut self, _: Option<&str>) {}
    fn draw_latest(
        &mut self,
        _: (u32, u32),
        _: &mut retroflux_video::FrameReceiver,
        _: impl FnOnce(),
    ) -> AppResult<bool> {
        panic!("no running frames expected")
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
}

impl Control for Recorder {
    fn command(&mut self, command: Command) {
        self.actions.push(command);
    }
    fn set_paused(&mut self, paused: bool) {
        self.paused.push(paused);
    }
    fn status(&mut self) -> Option<Status> {
        None
    }
    fn input(&mut self) -> Option<pad::Input> {
        None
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
    for platform in [Platform::Desktop, Platform::Android, Platform::TrimuiBrick] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        std::fs::create_dir(&root).unwrap();
        for name in ["First.pulse", "Second.pulse"] {
            std::fs::write(root.join(name), [0]).unwrap();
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
        app.draw(&mut surface, (1024, 768), || {}).unwrap();
        app.input(Event::Button(Button::Down, false));
        let launch = app.input(Event::Button(Button::X, false)).unwrap();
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
        app.draw(&mut surface, (1024, 768), || {}).unwrap();
        assert_eq!(surface.draws, 2);
        app.input(Event::Back);
        let screen = app.game().unwrap();
        assert_eq!(screen.control.paused, [true, false]);
        assert!(screen.control.actions.is_empty());
        app.finished(Some(&mut surface));
        assert!(surface.cleared);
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
