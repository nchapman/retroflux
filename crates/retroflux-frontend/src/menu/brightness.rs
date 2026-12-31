//! Host display controls, not a core setting. RetroArch 1.22.2 (69a4f0e)
//! menu/menu_setting.c:13789–13803 also gates brightness on frontend support.
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(50);

pub(super) struct Brightness {
    requests: Sender<Option<u8>>,
    replies: Receiver<Option<(u8, u8)>>,
    wake: Option<Instant>,
    confirmed: Option<(u8, u8)>,
}

impl Brightness {
    pub fn new(provider: impl Fn(Option<u8>) -> Option<(u8, u8)> + Send + 'static) -> Self {
        let (requests, rx) = mpsc::channel();
        let (tx, replies) = mpsc::channel();
        // Dropping the menu closes the request channel. A failed worker leaves
        // the control unavailable rather than blocking the event thread.
        let _ = std::thread::Builder::new()
            .name("retroflux-brightness".into())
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
        };
        result.request(None);
        result
    }

    fn request(&mut self, level: Option<u8>) {
        if self.requests.send(level).is_ok() {
            self.wake = Some(Instant::now() + POLL);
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
        self.confirmed = reply.filter(|&(level, max)| max > 0 && level <= max);
        true
    }

    pub fn ready(&self) -> Option<(u8, u8)> {
        self.confirmed.filter(|_| self.wake.is_none())
    }

    pub fn step(&mut self, right: bool) -> bool {
        let Some((level, max)) = self.ready() else {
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

    pub fn retry(&mut self) {
        if self.unavailable() {
            self.request(None);
        }
    }

    pub fn label(&self) -> String {
        match (self.wake, self.confirmed) {
            (Some(_), None) => "Reading…".into(),
            (Some(_), Some(_)) => "Applying…".into(),
            (None, None) => "Unavailable".into(),
            (None, Some((level, max))) => format!("{level} / {max}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(brightness: &mut Brightness) {
        let end = Instant::now() + Duration::from_secs(2);
        while !brightness.update(Instant::now()) {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert!(brightness.deadline().is_none());
    }

    #[test]
    fn failed_brightness_write_requires_readback_before_another_step() {
        let mut brightness = Brightness::new(|level| match level {
            None => Some((0, 10)),
            Some(1) => None,
            _ => panic!("unexpected write"),
        });
        assert_eq!(brightness.label(), "Reading…");
        finish(&mut brightness);
        assert_eq!(brightness.label(), "0 / 10");
        assert!(!brightness.step(false));
        assert!(brightness.step(true));
        assert_eq!(brightness.label(), "Applying…");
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
        for reply in [None, Some((0, 0)), Some((11, 10))] {
            let mut brightness = Brightness::new(move |_| reply);
            finish(&mut brightness);
            assert!(brightness.unavailable());
            assert!(!brightness.step(true));
            assert!(!brightness.step(false));
            assert!(!brightness.update(Instant::now()));
            assert!(brightness.deadline().is_none());
        }
    }
}
