use super::*;
use crate::{Command, Library, Status, pad};
use retroflux_video::frame_channel;

// Only the playback boundary is replaced; use the actual browser, layout,
// input routing, game screen and pause menu for both host configurations.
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
fn both_wrappers_launch_pause_recover_and_return_to_the_same_selection() {
    for platform in [Platform::Desktop, Platform::Android] {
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
        app.size = (1280, 960);
        let end = Instant::now() + Duration::from_secs(5);
        while app.menu.loading() {
            assert!(Instant::now() < end);
            app.update();
            std::thread::yield_now();
        }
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
        app.input(Event::Back);
        let screen = app.game().unwrap();
        assert_eq!(screen.control.paused, [true, false]);
        assert!(screen.control.actions.is_empty());
        app.finished(None);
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
