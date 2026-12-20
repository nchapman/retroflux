//! The same in-game screen runs in the launcher and standalone player. Device
//! and worker handles stay on the other side of `Control`.
mod overlay;

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::Presentation;
use retroflux_video::{FrameReceiver, FrameTiming};

use crate::pad::Input;
use crate::pause::{Key, Menu};
use crate::settings::{Snapshot, Video};
use crate::{AppResult, Command, Platform, Status, preview};
use overlay::Overlay;

pub trait Control {
    fn command(&mut self, command: Command);
    fn set_paused(&mut self, paused: bool);
    fn status(&mut self) -> Option<Status>;
    fn input(&mut self) -> Option<Input>;
    fn label(&mut self, _text: Option<&str>) {}
}

#[derive(Default)]
pub struct Draw {
    pub retry: bool,
    pub presented: Option<FrameTiming>,
}

pub struct GameScreen<C> {
    pub control: C,
    platform: Platform,
    title: String,
    frames: FrameReceiver,
    menu: Option<Menu>,
    settings: Option<Arc<Snapshot>>,
    slot: preview::Slot,
    applied: Option<Video>,
    video: Option<Video>,
    overlay: Overlay,
    notification: Option<String>,
    tapping: bool,
}

impl<C: Control> GameScreen<C> {
    pub fn new(
        platform: Platform,
        title: String,
        frames: FrameReceiver,
        video: Option<Video>,
        control: C,
    ) -> Self {
        Self {
            platform,
            title,
            frames,
            control,
            video,
            menu: None,
            settings: None,
            slot: Default::default(),
            applied: None,
            overlay: Default::default(),
            notification: None,
            tapping: false,
        }
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.overlay.deadline()
    }

    pub fn confirm_reset(&mut self, now: Instant) -> bool {
        self.overlay.press_reset(now)
    }

    pub fn cancel_reset(&mut self) -> bool {
        self.overlay.reset.take().is_some()
    }

    fn resume(&mut self) {
        self.menu = None;
        self.control.set_paused(false);
    }

    pub fn key(&mut self, key: Key, repeat: bool) {
        self.tapping = false;
        if let Some(menu) = &mut self.menu {
            if menu.dispatch(key, repeat, |action| self.control.command(action)) {
                self.resume();
            }
        } else if key == Key::Toggle {
            self.cancel_reset();
            self.control.set_paused(true);
            let mut menu = Menu::new(&self.title, self.platform);
            if let Some(settings) = &self.settings {
                menu.update(settings.clone());
            }
            menu.slot = self.slot.clone();
            self.menu = Some(menu);
        }
    }

    pub fn cancel_pointer(&mut self) {
        self.tapping = false;
        if let Some(menu) = &mut self.menu {
            menu.cancel_pointer();
        }
    }

    pub(crate) fn pointer(&mut self, down: bool, x: f32, y: f32) {
        if let Some(menu) = &mut self.menu {
            if menu.pointer(down, x, y, |action| self.control.command(action)) {
                self.resume();
            }
        } else if down {
            self.tapping = true;
        } else if self.tapping {
            self.key(Key::Toggle, false);
        }
    }

    pub(crate) fn reset_graphics(&mut self) {
        self.applied = None;
        self.notification = None;
        self.cancel_pointer();
        if let Some(menu) = &mut self.menu {
            menu.reset_graphics();
        }
    }

    /// Drain on the event thread. Some hosts sample pads on the worker, others
    /// deliver a batch of key transitions between consecutive presentations.
    pub fn process_input(&mut self) {
        while let Some(input) = self.control.input() {
            match input {
                Input::Key(code, repeat) => self.key(code, repeat),
                Input::Shortcut(action) if self.menu.is_none() => self.control.command(action),
                _ => (),
            }
        }
    }

    fn update(&mut self, now: Instant) {
        self.process_input();
        while let Some(mut status) = self.control.status() {
            if let Some(settings) = status.settings.take() {
                self.video = Some(settings.front.video);
                if let Some(menu) = &mut self.menu {
                    menu.update(settings.clone());
                }
                self.settings = Some(settings);
            }
            self.slot = std::mem::take(&mut status.slot);
            if let Some(menu) = &mut self.menu {
                menu.slot = self.slot.clone();
                if status.loaded {
                    self.resume();
                }
            }
            self.overlay.apply_status(status, now);
        }
    }

    pub fn draw(
        &mut self,
        presenter: &mut impl Presentation,
        size: (u32, u32),
        before_present: impl FnOnce(),
    ) -> AppResult<Draw> {
        let now = Instant::now();
        self.update(now);
        if self.video != self.applied
            && let Some(next) = self.video
        {
            if let Err(error) = next.apply(presenter, self.applied) {
                eprintln!("Unable to apply screen effect: {error}");
                self.control.command(Command::EffectUnavailable);
                self.video = Some(Video {
                    scanlines: None,
                    ..next
                });
            }
            self.applied = self.video;
        }
        let label = self.overlay.label(now);
        let notification = if self.menu.is_none() { label } else { None };
        if self.notification.as_deref() != notification {
            presenter.set_notification(notification);
            self.control.label(notification);
            self.notification = notification.map(str::to_owned);
        }
        if let Some(menu) = &mut self.menu {
            let retry = menu.draw(presenter, size, label, &mut self.frames, before_present)?;
            return Ok(Draw {
                retry,
                presented: None,
            });
        }
        let drawn = presenter.draw_latest(size, &mut self.frames, before_present)?;
        Ok(Draw {
            retry: false,
            presented: if drawn { self.frames.timing() } else { None },
        })
    }
}
