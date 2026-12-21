//! Single-window playback of compiled-in cores. The native worker owns the
//! session, audio and persistence; the desktop only supplies events and video.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_frontend::{Backend, Command as Action, Control, Launch, Platform, WgpuDisplay};
use retroflux_input::{Gamepads, Pad};
use retroflux_native::{EXTENSIONS, Game};
use retroflux_video::{Presenter, Scale};
use retroflux_window::{Application, KeyCode, Window};

use crate::{AppResult, controls};

pub fn arguments(run: Command) -> Command {
    // New libretro flags must not silently become accepted by native playback.
    let external = run
        .get_arguments()
        .map(|arg| arg.get_id())
        .filter(|id| {
            !matches!(
                id.as_str(),
                "core"
                    | "content"
                    | "fullscreen"
                    | "save-dir"
                    | "mute"
                    | "no-gamepads"
                    | "game-menu"
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    run.arg(
        Arg::new("native")
            .long("native")
            .display_order(1)
            .action(ArgAction::SetTrue)
            .requires("content")
            .conflicts_with_all(external)
            .help(format!(
                "Play {} content with a built-in core. Window only; no --headless or --frames. \
                 Supports --fullscreen, --save-dir, --mute and --no-gamepads. \
                 F1 or P opens the menu; F2 saves and F4 loads",
                EXTENSIONS.join(", ")
            )),
    )
}

fn launch(path: &Path) -> AppResult<Launch> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if !EXTENSIONS.iter().any(|s| s.eq_ignore_ascii_case(ext)) {
        return Err(format!(
            "unsupported native content; expected {}",
            EXTENSIONS.join(", ")
        )
        .into());
    }
    if !path.metadata()?.is_file() {
        return Err("expected a regular content file".into());
    }
    Ok(Launch {
        game: retroflux_library::Game {
            name: retroflux_library::game_title(&path.file_stem().unwrap().to_string_lossy()),
            path: path.to_owned(),
            emulator: None,
            system_alias: None,
        },
        platform: Platform::Desktop,
        fresh: false,
    })
}

pub fn run(path: &Path, args: &ArgMatches) -> AppResult<()> {
    let launch = launch(path)?;
    let saves = args
        .get_one::<PathBuf>("save-dir")
        .expect("defaulted by clap");
    // Keep ownership outside the window so close, worker exit and GPU failure
    // all join the worker and surface any save or load error.
    let mut session = None;
    let display = retroflux_window::run(args.get_flag("fullscreen"), |window, wake| {
        let presenter = WgpuDisplay::new(Presenter::new(window.clone(), Scale::Fit)?);
        let pads = if args.get_flag("no-gamepads") {
            None
        } else {
            Gamepads::new()
                .map_err(|e| eprintln!("Gamepad input unavailable: {e}"))
                .ok()
        };
        let notify = move || wake.frame_ready();
        let game = session.insert(if args.get_flag("mute") {
            Game::start_with_audio(launch, saves, notify, |_, _| None)?
        } else {
            Game::start(launch, saves, notify)?
        });
        let focused = window.has_focus();
        game.set_active(focused);
        Ok(Desktop {
            window,
            presenter,
            game,
            focused,
            keyboard: Pad::default(),
            deadline: None,
            pads,
        })
    });
    if let Some(game) = session
        && let Err(error) = game.finish()
    {
        return match display {
            Ok(()) => Err(error.into()),
            Err(draw) => Err(format!("{draw}; emulation also failed: {error}").into()),
        };
    }
    display
}

struct Desktop<'a> {
    window: Arc<Window>,
    presenter: WgpuDisplay,
    game: &'a mut Game,
    focused: bool,
    keyboard: Pad,
    deadline: Option<Instant>,
    pads: Option<Gamepads>,
}

fn key(game: &mut Game, keyboard: &mut Pad, code: KeyCode, pressed: bool) {
    use KeyCode::*;
    let screen = game.screen().expect("native screen");
    if screen.menu_open() || matches!(code, F1 | KeyP) {
        *keyboard = Pad::default();
        if pressed && let Some(key) = controls::menu_key(if code == KeyP { F1 } else { code }) {
            screen.key(key, false);
        }
    } else if let Some(button) = controls::default_button(code) {
        keyboard.buttons[button as usize] = pressed;
    } else if pressed {
        screen.control.command(match code {
            F2 => Action::Save,
            F4 => Action::Load,
            F6 | F7 => Action::Slot(code == F7),
            F9 => Action::Mute,
            Space => Action::ToggleFast,
            _ => return,
        });
    }
}

impl Application for Desktop<'_> {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        if !self.focused {
            return;
        }
        if code == KeyCode::KeyF && pressed {
            retroflux_window::toggle_fullscreen(&self.window);
        } else {
            key(self.game, &mut self.keyboard, code, pressed);
            self.window.request_redraw();
        }
    }

    fn focus(&mut self, focused: bool) {
        // RetroArch 69a4f0ea runloop.c:5540-5561,6540-6600 distinguishes
        // focus edges from pause presses. Let Game preserve an open menu.
        self.focused = focused;
        self.keyboard = Pad::default();
        self.game.set_active(focused);
        if !focused {
            self.game.pad(Pad::default());
        }
    }

    fn poll(&mut self, now: Instant) -> (retroflux_window::Action, Option<Instant>) {
        use retroflux_window::Action;
        if !self.focused {
            return (Action::Continue, None);
        }
        let mut pads = self.pads.as_mut().map(Gamepads::sample).unwrap_or_default();
        for (button, held) in pads[0].buttons.iter_mut().zip(self.keyboard.buttons) {
            *button |= held;
        }
        let action = if self.game.pads(pads) {
            self.keyboard = Pad::default();
            Action::Redraw
        } else {
            Action::Continue
        };
        (
            action,
            self.pads.as_ref().map(|_| now + Duration::from_millis(8)),
        )
    }

    fn draw(&mut self, window: &Window) -> AppResult<()> {
        let screen = self.game.screen().expect("native screen");
        let draw = screen.draw(&mut self.presenter, window.inner_size().into(), || {
            window.pre_present_notify()
        })?;
        self.deadline = screen.deadline();
        if draw.retry {
            window.request_redraw();
        }
        Ok(())
    }

    fn redraw_deadline(&self) -> Option<Instant> {
        self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_input::Button;
    use std::sync::mpsc;

    #[test]
    fn desktop_keyboard_pauses_without_stuck_buttons_and_uses_native_slots() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Demo.PULSE");
        std::fs::write(&path, [3]).unwrap();
        let launch = launch(&path).unwrap();
        assert_eq!(launch.platform, Platform::Desktop);
        assert_eq!(launch.game.name, "Demo");
        let (wake, wakes) = mpsc::channel();
        let mut game = Game::start_with_audio(
            launch,
            directory.path(),
            move || wake.send(()).unwrap(),
            |_, _| panic!("unexpected audio"),
        )
        .unwrap();
        let mut keyboard = Pad::default();
        key(&mut game, &mut keyboard, KeyCode::KeyZ, true);
        assert!(keyboard.buttons[Button::B as usize]);
        key(&mut game, &mut keyboard, KeyCode::KeyP, true);
        assert_eq!(keyboard, Pad::default());
        game.set_active(true);
        assert!(!game.running());
        game.set_active(false);
        key(&mut game, &mut keyboard, KeyCode::F1, true);
        assert!(!game.screen().unwrap().menu_open());
        for (code, message) in [(KeyCode::F2, "Saved state"), (KeyCode::F4, "Loaded state")] {
            key(&mut game, &mut keyboard, code, true);
            wakes.recv_timeout(Duration::from_secs(5)).unwrap();
            let status = game.screen().unwrap().control.status().unwrap();
            assert!(status.message.starts_with(message), "{}", status.message);
        }
        game.finish().unwrap();
    }
}
