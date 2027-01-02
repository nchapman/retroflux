//! Host device controls, not libretro settings. RetroArch v1.22.2
//! (69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576) gates brightness on frontend
//! support (menu/menu_setting.c:13789–13803) and separates gain from mute
//! (audio/audio_driver.c:449–464,1794–1804). Here the host reports speaker
//! mute independently of the adjustable level.
use retroflux_browser::TaskWake;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

// Poll-only hosts check fast local replies within a frame; back off if the provider is slow.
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
    wake: TaskWake,
    pub(super) pending: bool,
    // None for event-driven hosts; otherwise armed only while pending.
    poll_at: Option<Instant>,
    confirmed: Option<(u8, u8, bool)>,
    show_percent: bool,
}

impl Level {
    pub fn new(
        wake: Option<super::HostWake>,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + 'static,
    ) -> Self {
        let notify = TaskWake::default();
        let worker = notify.clone();
        let (requests, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        // Dropping the menu closes the request channel. A failed worker leaves
        // the control unavailable rather than blocking the event thread.
        let _ = std::thread::Builder::new()
            .name("retroflux-level".into())
            .spawn(move || {
                while let Ok(request) = rx.recv() {
                    let Ok(reply) = catch_unwind(AssertUnwindSafe(|| provider(request))) else {
                        // Retire the provider before notifying: the owner must see
                        // disconnection even if it updates immediately.
                        drop(rx);
                        drop(tx);
                        worker.post();
                        return;
                    };
                    if tx.send(reply).is_err() {
                        break;
                    }
                    worker.post();
                }
            });
        let mut result = Self {
            requests,
            replies,
            wake: notify,
            pending: false,
            poll_at: None,
            confirmed: None,
            show_percent: false,
        };
        if let Some(wake) = wake {
            result.set_waker(wake);
        }
        result.request(None);
        result
    }

    pub fn set_waker(&mut self, wake: super::HostWake) {
        self.poll_at = None;
        self.wake.connect(wake);
    }

    pub fn with_percent_label(mut self) -> Self {
        self.show_percent = true;
        self
    }

    fn request(&mut self, level: Option<u8>) {
        // A reply may have been consumed before the previous post arrived.
        self.wake.rearm();
        self.pending = self.requests.send(level).is_ok();
        self.poll_at =
            (self.pending && !self.wake.connected()).then(|| Instant::now() + FIRST_CHECK);
        if !self.pending {
            self.confirmed = None;
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.poll_at
    }

    pub fn update(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        self.wake.rearm();
        let reply = match self.replies.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => {
                if self.poll_at.is_some_and(|due| now >= due) {
                    self.poll_at = Some(now + POLL);
                }
                return false;
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.pending = false;
        self.poll_at = None;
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
        let Some((level, max, _)) = self.confirmed.filter(|_| !self.pending) else {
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
        !self.pending && self.confirmed.is_none()
    }

    pub fn refresh(&mut self) {
        if !self.pending {
            self.request(None);
        }
    }

    pub fn retry(&mut self) {
        if self.unavailable() {
            self.request(None);
        }
    }

    pub fn label(&self) -> String {
        match (self.pending, self.confirmed) {
            (true, None) => "Reading…".into(),
            (false, None) => "Unavailable".into(),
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
    fn owner_wakes_after_readback_or_failure_without_response_deadlines() {
        let mut menu = crate::menu::Menu::default();
        let (tx, wakes) = mpsc::channel();
        menu.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        menu.set_live_brightness_provider(|request| match request {
            None => Some((2, 10)),
            Some(3) => Some((4, 10)),
            _ => None,
        });
        assert!(menu.level_deadline().is_none());
        #[cfg(feature = "playback")]
        assert!(menu.sleep_busy(false));
        let brightness = menu.preferences.brightness.as_mut().unwrap();
        for expected in ["2 / 10", "4 / 10", "Unavailable"] {
            assert!(brightness.deadline().is_none());
            assert!(!brightness.step(true));
            wakes.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(brightness.update(Instant::now()));
            assert_eq!(brightness.label(), expected);
            assert_eq!(brightness.step(true), expected != "Unavailable");
        }
        menu.set_live_speaker_volume_provider(|_| None);
        assert!(menu.level_deadline().is_none());
        wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(menu.poll_levels(Instant::now()));
        assert!(menu.preferences.speaker_volume.unwrap().unavailable());
    }

    #[test]
    fn replacing_the_owner_replays_pending_and_redirects_future_readbacks() {
        let mut menu = crate::menu::Menu::default();
        let (old, retired) = mpsc::channel();
        menu.set_waker(std::sync::Arc::new(move || old.send(()).unwrap()));
        menu.set_live_speaker_volume_provider(|request| Some((request.unwrap_or(2), 6, false)));
        retired.recv_timeout(Duration::from_secs(2)).unwrap();

        let (tx, wakes) = mpsc::channel();
        menu.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(menu.poll_levels(Instant::now()));
        assert!(menu.preferences.speaker_volume.as_mut().unwrap().step(true));
        wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(menu.poll_levels(Instant::now()));
        assert!(retired.try_recv().is_err());
        assert_eq!(menu.preferences.speaker_volume.unwrap().label(), "50%");
    }

    #[test]
    fn a_panicking_provider_wakes_the_owner_to_retire_the_request() {
        let mut menu = crate::menu::Menu::default();
        let (tx, wakes) = mpsc::channel();
        menu.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        menu.set_speaker_volume_provider(|_| panic!("provider failed"));
        wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(menu.poll_levels(Instant::now()));
        let volume = menu.preferences.speaker_volume.as_mut().unwrap();
        assert!(volume.unavailable());
        volume.retry();
        assert!(volume.unavailable());
        assert!(volume.deadline().is_none());
    }

    #[test]
    fn poll_only_hosts_back_off_until_the_reply_arrives() {
        let (tx, rx) = mpsc::channel();
        let mut level = Level::new(None, move |_| rx.recv().unwrap());
        let first = level.deadline().unwrap();
        assert!(!level.update(first));
        assert_eq!(level.deadline(), Some(first + POLL));
        tx.send(Some((2, 6, false))).unwrap();
        finish(&mut level);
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
                wake: TaskWake::default(),
                pending: true,
                poll_at: Some(Instant::now()),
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
        let mut volume = Level::new(None, |request| match request {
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
        let mut brightness = Level::new(None, |level| match level {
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
            let mut brightness = Level::new(None, move |_| reply);
            finish(&mut brightness);
            assert!(brightness.unavailable());
            assert!(!brightness.step(true));
            assert!(!brightness.step(false));
            assert!(!brightness.update(Instant::now()));
            assert!(brightness.deadline().is_none());
        }
    }
}
