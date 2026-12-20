use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use retroflux_frontend::{AppResult, Application, Draw, Event};
use retroflux_input::{Button, Pad};
use retroflux_native::{Game, log_launch};
use sdl2::event::{Event as SdlEvent, EventType, WindowEvent};
use sdl2::joystick::Joystick;

use crate::core::Core;
use crate::display::Screen;
use crate::input::{Action, Controls};
use crate::{Device, Storage};

/// The triple buffer retains the latest image. Queue only one notice so
/// unlimited fast-forward can't fill SDL's input queue during a swap.
#[derive(Default)]
pub struct Wakes(Arc<AtomicBool>);

impl Wakes {
    pub fn sender(&self, events: &sdl2::EventSubsystem) -> impl Fn() + Send + 'static {
        let sender = events.event_sender();
        let queued = self.0.clone();
        move || {
            if queued.swap(true, Ordering::AcqRel) {
                return;
            }
            let notice = SdlEvent::User {
                timestamp: 0,
                window_id: 0,
                type_: EventType::User as u32,
                code: 0,
                data1: std::ptr::null_mut(),
                data2: std::ptr::null_mut(),
            };
            if sender.push_event(notice).is_err() {
                queued.store(false, Ordering::Release);
            }
        }
    }

    pub fn received(&self, event: &SdlEvent) -> bool {
        if !matches!(event, SdlEvent::User { type_, .. } if *type_ == EventType::User as u32) {
            return false;
        }
        // Rearm before sampling the latest frame or draining worker status.
        self.0.swap(false, Ordering::AcqRel)
    }
}

struct Host {
    app: Application<Game>,
    storage: Storage,
    ready: Option<PathBuf>,
    core: Option<Core>,
    controls: Controls,
    wakes: Wakes,
    pad: Pad,
    focused: bool,
    dirty: bool,
}

fn draw(
    ready: &mut Option<PathBuf>,
    render: impl FnOnce(&mut dyn FnMut()) -> AppResult<Draw>,
) -> AppResult<()> {
    // Library draws have no game frame timing. Observe the pre-swap callback,
    // but don't signal until the swap and the whole draw have returned.
    let mut presenting = false;
    let result = render(&mut || presenting = true)?;
    if presenting
        && !result.retry
        && let Some(path) = ready.take()
        && let Err(error) = std::fs::write(&path, b"ready\n")
    {
        eprintln!("Cannot write RETROFLUX_READY {}: {error}", path.display());
    }
    Ok(())
}

impl Host {
    fn sample(&mut self, events: &sdl2::EventSubsystem) {
        if let Some(game) = self.app.game() {
            self.dirty |= game.pad(self.pad);
        } else if let Some(input) = self.app.poll(Instant::now(), self.pad) {
            if matches!(input, Event::Button(Button::A | Button::X, false)) && self.app.playable() {
                log_launch("library confirm");
            }
            if let Some(launch) = self.app.input(input) {
                log_launch("starting game");
                let wake = self.wakes.sender(events);
                self.app.start(match &self.core {
                    Some(core) => core.start(launch, &self.storage.saves, wake),
                    None => Game::start(launch, &self.storage.saves, wake),
                });
                if let Some(game) = self.app.game() {
                    log_launch("game attached");
                    game.pad(self.pad);
                }
            }
            self.dirty = true;
        }
    }

    fn reset(&mut self, events: &sdl2::EventSubsystem) {
        self.pad = Pad::default();
        self.controls = Controls::new(self.storage.device);
        self.app.reset_input();
        self.sample(events);
    }

    fn update(&mut self, screen: &mut Screen, events: &sdl2::EventSubsystem) -> AppResult<u32> {
        if let Some(game) = self.app.game() {
            game.set_active(self.focused);
            if game.finished() {
                self.app.finished(Some(screen));
                self.dirty = true;
            }
        }
        let now = Instant::now();
        if self.focused
            && self
                .app
                .game()
                .is_none_or(|game| game.repeat_deadline().is_some_and(|due| due <= now))
        {
            self.sample(events);
        }
        self.dirty |= self.app.update();
        if self.dirty || self.app.deadline().is_some_and(|due| due <= now) {
            draw(&mut self.ready, |before| {
                self.app.draw(screen, self.storage.device.size(), before)
            })?;
            self.dirty = false;
        }
        let repeat = self.app.game().and_then(|game| game.repeat_deadline());
        // Bound even an idle wait so a failed SDL push or worker panic cannot
        // strand the host. Round up to avoid spinning near a repeat deadline.
        let delay = self
            .app
            .deadline()
            .into_iter()
            .chain(repeat)
            .min()
            .map(|due| due.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::MAX);
        Ok(delay.as_micros().div_ceil(1000).clamp(1, 1000) as u32)
    }
}

// Never substitute an arbitrary USB pad for the only way back to the launcher.
fn accepts_pad(device: Device, name: &str, buttons: u32, hats: u32) -> bool {
    match device {
        Device::Brick => true,
        Device::Rg40xxV => name.contains("ANBERNIC-keys") && buttons >= 9 && hats > 0,
    }
}

fn open(device: Device, joysticks: &sdl2::JoystickSubsystem, index: u32) -> Option<Joystick> {
    match joysticks.open(index) {
        Ok(stick) => {
            let name = stick.name();
            let buttons = stick.num_buttons();
            let hats = stick.num_hats();
            eprintln!(
                "{device:?} input: {name:?} ({buttons} buttons, {} axes, {hats} hats)",
                stick.num_axes()
            );
            if !accepts_pad(device, &name, buttons, hats) {
                eprintln!(
                    "Skipping joystick {index}: expected ANBERNIC-keys with MENU (8) and a hat"
                );
                return None;
            }
            Some(stick)
        }
        Err(err) => {
            eprintln!("Cannot open joystick {index}: {err}");
            None
        }
    }
}

pub fn run(
    storage: Storage,
    fullscreen: bool,
    ready: Option<PathBuf>,
    trusted: Option<(PathBuf, String)>,
) -> AppResult<()> {
    let device = storage.device;
    eprintln!("Retroflux device: {device:?}");
    let sdl = sdl2::init()?;
    let mut screen = Screen::new(device, fullscreen)?;
    let events = sdl.event()?;
    let mut pump = sdl.event_pump()?;
    let joysticks = sdl.joystick()?;
    let mut stick = (0..joysticks.num_joysticks()?).find_map(|i| open(device, &joysticks, i));
    if fullscreen && stick.is_none() {
        return Err(format!("Missing {device:?} controller").into());
    }
    // Host drops before Screen on every exit, including failed draws.
    let core = match trusted {
        Some((path, types)) => Some(Core::new(&path, &types, &storage.roms, screen.output()?)?),
        None => None,
    };
    let mut host = Host {
        app: storage.application(core.as_ref())?,
        core,
        storage,
        ready,
        controls: Controls::new(device),
        wakes: Wakes::default(),
        pad: Pad::default(),
        focused: true,
        dirty: true,
    };
    'main: loop {
        let timeout = host.update(&mut screen, &events)?;
        let first = pump.wait_event_timeout(timeout);
        for event in first.into_iter().chain(pump.poll_iter()).take(128) {
            let id = stick.as_ref().map(Joystick::instance_id);
            match event {
                SdlEvent::Quit { .. }
                | SdlEvent::Window {
                    win_event: WindowEvent::Close,
                    ..
                } => break 'main,
                SdlEvent::Window { win_event, .. } => {
                    match win_event {
                        WindowEvent::FocusLost | WindowEvent::Minimized => {
                            host.focused = false;
                            host.reset(&events);
                        }
                        WindowEvent::FocusGained => host.focused = true,
                        WindowEvent::Exposed | WindowEvent::Restored => (),
                        _ => continue,
                    }
                    host.dirty = true;
                }
                SdlEvent::JoyDeviceRemoved { which, .. } if Some(which) == id => {
                    stick = None;
                    host.reset(&events);
                }
                SdlEvent::JoyDeviceAdded { which, .. } if stick.is_none() => {
                    stick = open(device, &joysticks, which)
                }
                _ if host.wakes.received(&event) => host.dirty |= host.app.playing(),
                _ if host.focused => match host.controls.handle(&event, id) {
                    Some(Action::Pad(pad)) => {
                        host.pad = pad;
                        host.sample(&events);
                    }
                    Some(Action::Menu) if host.app.can_go_back() => {
                        host.app.input(Event::Back);
                        host.dirty = true;
                    }
                    Some(Action::Menu | Action::Quit) => break 'main,
                    None => (),
                },
                _ => (),
            }
        }
    }
    host.app.close()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anbernic_requires_its_builtin_pad_with_menu_and_dpad() {
        let device = Device::Rg40xxV;
        assert!(accepts_pad(device, "ANBERNIC-keys", 12, 1));
        assert!(!accepts_pad(device, "USB gamepad", 12, 1));
        assert!(!accepts_pad(device, "ANBERNIC-keys", 8, 1));
        assert!(!accepts_pad(device, "ANBERNIC-keys", 12, 0));
        assert!(accepts_pad(Device::Brick, "USB gamepad", 8, 0));
    }

    #[test]
    fn ready_follows_the_first_successful_presentation_only() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let marker = dir.path().join("ready");
        let mut ready = Some(marker.clone());
        draw(&mut ready, |_| Ok(Draw::default()))?;
        assert!(!marker.exists());
        draw(&mut ready, |before| {
            before();
            Ok(Draw {
                retry: true,
                ..Draw::default()
            })
        })?;
        assert!(!marker.exists());
        let failed = draw(&mut ready, |before| {
            before();
            Err("failed presentation".into())
        });
        assert!(failed.is_err());
        assert!(!marker.exists());
        let present = |before: &mut dyn FnMut()| {
            before();
            assert!(!marker.exists());
            Ok(Draw::default())
        };
        draw(&mut ready, present)?;
        assert_eq!(std::fs::read(&marker)?, b"ready\n");
        std::fs::remove_file(&marker)?;
        draw(&mut ready, present)?;
        assert!(!marker.exists());
        Ok(())
    }

    #[test]
    fn marker_errors_are_nonfatal_and_not_retried() -> AppResult<()> {
        let dir = tempfile::tempdir()?;
        let mut ready = Some(dir.path().to_owned());
        draw(&mut ready, |before| {
            before();
            Ok(Draw::default())
        })?;
        assert!(ready.is_none());
        Ok(())
    }

    #[test]
    fn a_stalled_display_queues_one_wake_ahead_of_quit() {
        let sdl = sdl2::init().unwrap();
        let events = sdl.event().unwrap();
        let mut pump = sdl.event_pump().unwrap();
        let wakes = Wakes::default();
        let wake = wakes.sender(&events);
        for _ in 0..10_000 {
            wake();
        }
        // An unrelated event must not rearm the producer while its notice is queued.
        let quit = SdlEvent::Quit { timestamp: 0 };
        assert!(!wakes.received(&quit));
        wake();
        events.push_event(quit).unwrap();
        let mut queued = pump
            .poll_iter()
            .filter(|event| matches!(event, SdlEvent::User { .. } | SdlEvent::Quit { .. }));
        assert!(wakes.received(&queued.next().unwrap()));
        assert!(matches!(queued.next(), Some(SdlEvent::Quit { .. })));
        assert!(queued.next().is_none());
        wake();
        assert!(pump.poll_iter().any(|event| wakes.received(&event)));
    }
}
