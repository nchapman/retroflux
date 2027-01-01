//! The library’s in-game screen. Device and worker handles stay behind `Control`.
mod overlay;
mod portal;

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
    pub(crate) system: Option<String>,
    pub(crate) portal: portal::Portal,
    pub(crate) cadence: crate::cadence::Cadence,
    pub(crate) accent: retroflux_ui::Color,
    zoom: f32,
    menu: Option<Menu>,
    settings: Option<Arc<Snapshot>>,
    slot: preview::Slot,
    undo: Option<crate::Undo>,
    applied: Option<Video>,
    video: Option<Video>,
    overlay: Overlay,
    notification: Option<String>,
    // Pause and the gameplay HUD alternate ownership of one shaping cache.
    hud: Option<Box<retroflux_ui::Ui>>,
    toast: Option<retroflux_ui::Frame<()>>,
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
            system: None,
            portal: Default::default(),
            cadence: Default::default(),
            accent: retroflux_ui::clean::MINT,
            zoom: 1.,
            control,
            video,
            menu: None,
            settings: None,
            slot: Default::default(),
            undo: None,
            applied: None,
            overlay: Default::default(),
            notification: None,
            hud: None,
            toast: None,
            tapping: false,
        }
    }

    #[cfg(feature = "playback")]
    pub(crate) fn resume_pending(&self) -> bool {
        self.menu.as_ref().is_some_and(Menu::resume_pending)
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.overlay
            .deadline()
            .into_iter()
            .chain(self.portal.deadline())
            .min()
    }

    pub fn confirm_reset(&mut self, now: Instant) -> bool {
        self.overlay.press_reset(now)
    }

    pub fn cancel_reset(&mut self) -> bool {
        self.overlay.reset.take().is_some()
    }

    fn resume(&mut self) {
        self.hud = self.menu.take().map(|menu| Box::new(menu.into_ui()));
        self.control.set_paused(false);
    }

    pub fn key(&mut self, key: Key, repeat: bool) {
        if self.portal.busy() {
            return;
        }
        self.tapping = false;
        if let Some(menu) = &mut self.menu {
            if menu.dispatch(key, repeat, |action| {
                self.portal.command(&mut self.control, action)
            }) {
                self.resume();
            }
        } else if key == Key::Toggle {
            self.cancel_reset();
            self.control.set_paused(true);
            let ui = self.hud.take().map_or_else(crate::ui::new, |ui| *ui);
            let mut menu = Menu::with_ui(&self.title, self.platform, ui);
            menu.accent = self.accent;
            menu.system.clone_from(&self.system);
            menu.zoom = self.zoom;
            if let Some(settings) = &self.settings {
                menu.update(settings.clone());
            }
            menu.slot = self.slot.clone();
            menu.set_undo(self.undo);
            self.menu = Some(menu);
        }
    }

    pub(crate) fn set_zoom(&mut self, zoom: f32) {
        if self.zoom != zoom {
            self.zoom = zoom;
            self.cancel_pointer();
            if let Some(menu) = &mut self.menu {
                menu.zoom = zoom;
                menu.reset_graphics();
            }
        }
    }

    pub fn cancel_pointer(&mut self) {
        self.tapping = false;
        if let Some(menu) = &mut self.menu {
            menu.cancel_pointer();
        }
    }

    pub(crate) fn pointer(&mut self, down: bool, x: f32, y: f32) {
        if self.portal.busy() {
            return;
        }
        if let Some(menu) = &mut self.menu {
            if menu.pointer(down, x, y, |action| {
                self.portal.command(&mut self.control, action)
            }) {
                self.resume();
            }
        } else if down {
            self.tapping = true;
        } else if self.tapping {
            self.key(Key::Toggle, false);
        }
    }

    pub(crate) fn reset_graphics(&mut self) {
        self.portal.interrupt(&mut self.control);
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
            if self.portal.busy() {
                continue;
            }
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
            self.undo = status.undo;
            if let (Some(menu), Some(request)) =
                (&mut self.menu, status.menu_reset.or(status.menu_load))
                && menu.finish_request(request, status.menu_reset.is_some() || status.loaded)
            {
                self.resume();
            }
            if let Some(menu) = &mut self.menu {
                menu.slot = self.slot.clone();
                menu.set_undo(self.undo);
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
        self.prepare(presenter, now, None);
        self.present(presenter, size, before_present, now)
    }

    pub(crate) fn set_device_notice(&mut self, text: Option<String>) {
        self.overlay.device = text;
    }

    pub(crate) fn prepare(
        &mut self,
        presenter: &mut impl Presentation,
        now: Instant,
        power: Option<&mut crate::power::Monitor>,
    ) {
        self.update(now);
        // Queued input can open Pause during this update. Share the library's
        // latest reading immediately, without polling during active gameplay.
        let warning = if let Some(power) = power {
            if let Some(pause) = &mut self.menu {
                power.update(now);
                pause.battery = power.battery;
                pause.warning = power.warning.as_ref().map(|(text, _)| text.clone());
            }
            power.warning.as_ref().map(|(text, _)| text.as_str())
        } else {
            None
        };
        if self.video != self.applied
            && let Some(next) = self.video
        {
            presenter.set_scale(next.scale);
            self.applied = self.video;
        }
        let label = self.overlay.label(now);
        let notification = if self.menu.is_none() {
            warning.or(label)
        } else {
            None
        };
        if self.notification.as_deref() != notification {
            self.toast = None;
            self.control.label(notification);
            self.notification = notification.map(str::to_owned);
        }
    }

    fn present(
        &mut self,
        presenter: &mut impl Presentation,
        size: (u32, u32),
        before_present: impl FnOnce(),
        now: Instant,
    ) -> AppResult<Draw> {
        let label = self.overlay.label(now);
        if let Some(menu) = &mut self.menu {
            let retry = menu.draw(presenter, size, label, &mut self.frames, before_present)?;
            return Ok(Draw {
                retry,
                presented: None,
            });
        }
        if let Some(text) = self.notification.as_deref()
            && let Some(viewport) = retroflux_ui::Viewport::new(size.0, size.1, 480., self.zoom)
        {
            use retroflux_ui::clean::{Screen, Style};
            let ui = self.hud.get_or_insert_with(|| Box::new(crate::ui::new()));
            if self
                .toast
                .as_ref()
                .is_some_and(|frame| frame.viewport() != viewport)
            {
                self.toast = None;
            }
            let frame = self.toast.get_or_insert_with(|| {
                let mut screen = Screen::with_accent(ui, viewport, Style::Overlay, self.accent);
                screen.toast(text, crate::ui::toast_icon(text));
                screen.finish()
            });
            return presenter.draw_overlay(size, ui, frame, &mut self.frames, before_present);
        }
        let drawn = presenter.draw_latest(size, &mut self.frames, before_present)?;
        Ok(Draw {
            retry: false,
            presented: if drawn { self.frames.timing() } else { None },
        })
    }
}
