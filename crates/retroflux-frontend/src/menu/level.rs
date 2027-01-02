//! Host device controls, not libretro settings. RetroArch v1.22.2
//! (69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576) gates brightness on frontend
//! support (menu/menu_setting.c:13789–13803) and separates gain from mute
//! (audio/audio_driver.c:449–464,1794–1804). Here the host reports speaker
//! mute independently of the adjustable level.
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

// Check fast local replies within a frame; back off if the provider is slow.
const FIRST_CHECK: Duration = Duration::from_millis(8);
const POLL: Duration = Duration::from_millis(50);
const NOTICE: Duration = Duration::from_millis(1500);

impl super::Menu {
    pub(crate) fn adjust_device(&mut self, action: super::Message, up: bool) -> bool {
        if !self.active() {
            return false;
        }
        let Some(level) = self.preferences.level_mut(action) else {
            return false;
        };
        if level.unavailable() {
            level.retry();
        } else {
            level.step(up);
        }
        // Also show the confirmed value at a limit, without queuing a write.
        self.device_notice = Some((action, Instant::now() + NOTICE));
        true
    }

    pub(super) fn expire_notice(&mut self, now: Instant) -> bool {
        if self.device_notice.is_some_and(|(_, until)| now >= until) {
            self.device_notice = None;
            return true;
        }
        false
    }
}

pub(super) struct Level {
    requests: Sender<Option<u8>>,
    replies: Receiver<Option<(u8, u8, bool)>>,
    wake: Option<Instant>,
    confirmed: Option<(u8, u8, bool)>,
    show_percent: bool,
}

impl Level {
    pub fn new(provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + 'static) -> Self {
        let (requests, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        // Dropping the menu closes the request channel. A failed worker leaves
        // the control unavailable rather than blocking the event thread.
        let _ = std::thread::Builder::new()
            .name("retroflux-level".into())
            .spawn(move || {
                for request in rx {
                    if tx.send(provider(request)).is_err() {
                        break;
                    }
                }
            });
        let mut result = Self {
            requests,
            replies,
            wake: None,
            confirmed: None,
            show_percent: false,
        };
        result.request(None);
        result
    }

    pub fn with_percent_label(mut self) -> Self {
        self.show_percent = true;
        self
    }

    fn request(&mut self, level: Option<u8>) {
        if self.requests.send(level).is_ok() {
            self.wake = Some(Instant::now() + FIRST_CHECK);
        } else {
            self.confirmed = None;
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.wake
    }

    pub fn update(&mut self, now: Instant) -> bool {
        let Some(wake) = self.wake else { return false };
        let reply = match self.replies.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => {
                if now >= wake {
                    self.wake = Some(now + POLL);
                }
                return false;
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.wake = None;
        // Even a failed write might have reached the device. Never base the
        // next step on a stale value: require a successful read first.
        self.confirmed = reply.filter(|&(level, max, _)| max > 0 && level <= max);
        true
    }

    pub fn has_reading(&self) -> bool {
        self.confirmed.is_some()
    }

    pub fn muted(&self) -> bool {
        matches!(self.confirmed, Some((_, _, true)))
    }

    pub fn step(&mut self, right: bool) -> bool {
        let Some((level, max, _)) = self.confirmed.filter(|_| self.wake.is_none()) else {
            return false;
        };
        let next = level
            .saturating_add_signed(if right { 1 } else { -1 })
            .min(max);
        if next == level {
            return false;
        }
        self.request(Some(next));
        true
    }

    pub fn unavailable(&self) -> bool {
        self.wake.is_none() && self.confirmed.is_none()
    }

    pub fn refresh(&mut self) {
        if self.wake.is_none() {
            self.request(None);
        }
    }

    pub fn retry(&mut self) {
        if self.unavailable() {
            self.request(None);
        }
    }

    pub fn label(&self) -> String {
        match (self.wake, self.confirmed) {
            (Some(_), None) => "Reading…".into(),
            (None, None) => "Unavailable".into(),
            // Keep the confirmed value in place until readback, even on repeat.
            (_, Some((level, max, _))) => {
                let status = if self.muted() { " (muted)" } else { "" };
                if self.show_percent {
                    let max = u16::from(max);
                    let percent = (u16::from(level) * 100 + max / 2) / max;
                    format!("{percent}%{status}")
                } else {
                    format!("{level} / {max}{status}")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(level: &mut Level) {
        let end = Instant::now() + Duration::from_secs(2);
        while !level.update(Instant::now()) {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert!(level.deadline().is_none());
    }

    #[test]
    fn a_shortcut_at_the_limit_shows_then_retires_feedback_without_writing() {
        use crate::menu::{Menu, Message};
        let mut menu = Menu::default();
        menu.set_brightness_provider(|_| Some((10, 10)));
        finish(menu.preferences.brightness.as_mut().unwrap());
        assert!(menu.adjust_device(Message::Brightness, true));
        let deadline = menu.deadline().unwrap();
        assert!(
            menu.preferences
                .brightness
                .as_ref()
                .unwrap()
                .deadline()
                .is_none()
        );
        assert!(!menu.expire_notice(deadline - Duration::from_millis(1)));
        assert!(menu.expire_notice(deadline));
        assert!(menu.deadline().is_none());
    }

    #[test]
    fn one_menu_poll_drains_both_ready_replies() {
        let pending = |reply| {
            let (tx, replies) = mpsc::channel();
            tx.send(reply).unwrap();
            Level {
                requests: mpsc::channel().0,
                replies,
                wake: Some(Instant::now()),
                confirmed: None,
                show_percent: false,
            }
        };
        let mut menu = crate::menu::Menu::default();
        menu.preferences.brightness = Some(pending(None));
        menu.preferences.speaker_volume = Some(pending(Some((2, 6, true))));
        assert!(menu.update());
        assert!(menu.deadline().is_none());
        assert!(menu.preferences.brightness.unwrap().unavailable());
        assert!(menu.preferences.speaker_volume.unwrap().muted());
    }

    #[test]
    fn live_volume_row_and_shortcut_round_confirmed_steps_to_percent() {
        use crate::menu::{Menu, Message};
        let mut menu = Menu::default();
        menu.set_live_speaker_volume_provider(|request| match request {
            None => Some((0, 30, false)),
            Some(1) => Some((1, 30, false)),
            Some(2) => Some((2, 30, true)),
            Some(3) => Some((15, 30, true)),
            Some(16) => Some((30, 30, false)),
            _ => None,
        });
        let action = Message::SpeakerVolume;
        assert_eq!(menu.preferences.level(action).unwrap().label(), "Reading…");
        finish(menu.preferences.level_mut(action).unwrap());
        let mut previous = "0%";
        for (up, expected) in [
            (true, "3%"),
            (true, "7% (muted)"),
            (true, "50% (muted)"),
            (true, "100%"),
            (false, "Unavailable"),
        ] {
            assert!(menu.adjust_device(action, up));
            assert_eq!(
                menu.device_label().unwrap().0,
                format!("Speaker volume: {previous}")
            );
            finish(menu.preferences.level_mut(action).unwrap());
            assert_eq!(menu.preferences.level(action).unwrap().label(), expected);
            assert_eq!(
                menu.device_label().unwrap().0,
                format!("Speaker volume: {expected}")
            );
            previous = expected;
        }
    }

    #[test]
    fn muted_volume_steps_from_confirmed_levels_and_only_readback_changes_mute() {
        let mut volume = Level::new(|request| match request {
            None => Some((2, 6, true)),
            Some(3) => Some((5, 6, true)),
            Some(6) => Some((6, 6, false)),
            _ => None,
        });
        finish(&mut volume);
        assert_eq!(volume.label(), "2 / 6 (muted)");
        assert!(volume.step(true));
        assert_eq!(volume.label(), "2 / 6 (muted)");
        assert!(!volume.step(false));
        finish(&mut volume);
        assert_eq!(volume.label(), "5 / 6 (muted)");
        assert!(volume.step(true));
        finish(&mut volume);
        assert_eq!(volume.label(), "6 / 6");
        assert!(!volume.step(true));
    }

    #[test]
    fn failed_brightness_write_requires_readback_before_another_step() {
        let mut brightness = Level::new(|level| match level {
            None => Some((0, 10, false)),
            Some(1) => None,
            _ => panic!("unexpected write"),
        });
        assert_eq!(brightness.label(), "Reading…");
        finish(&mut brightness);
        assert_eq!(brightness.label(), "0 / 10");
        assert!(!brightness.step(false));
        assert!(brightness.step(true));
        assert_eq!(brightness.label(), "0 / 10");
        assert!(!brightness.step(true));
        finish(&mut brightness);
        assert_eq!(brightness.label(), "Unavailable");
        assert!(!brightness.step(true));
        brightness.retry();
        finish(&mut brightness);
        assert_eq!(brightness.label(), "0 / 10");
    }

    #[test]
    fn absent_or_invalid_brightness_never_enables_writes_or_idle_polling() {
        for reply in [None, Some((0, 0, true)), Some((11, 10, false))] {
            let mut brightness = Level::new(move |_| reply);
            finish(&mut brightness);
            assert!(brightness.unavailable());
            assert!(!brightness.step(true));
            assert!(!brightness.step(false));
            assert!(!brightness.update(Instant::now()));
            assert!(brightness.deadline().is_none());
        }
    }
}
