//! Shared controller cadence for the launcher and paused game menus.
use std::time::{Duration, Instant};

pub(crate) struct Held<T> {
    pub button: T,
    start: Instant,
    next: Instant,
}

/// Both library and pause controls start on an edge and repeat only
/// navigation. Changing the selected button starts a fresh hold.
pub(crate) fn sample<T: Copy + Eq>(
    held: &mut Option<Held<T>>,
    button: T,
    navigation: bool,
    now: Instant,
) -> Option<bool> {
    if let Some(previous) = held
        && previous.button == button
    {
        return (navigation && previous.repeat(now)).then_some(true);
    }
    *held = Some(Held::new(button, now));
    Some(false)
}

impl<T> Held<T> {
    pub fn new(button: T, now: Instant) -> Self {
        Self {
            button,
            start: now,
            next: now + Duration::from_millis(300),
        }
    }

    pub fn deadline(&self) -> Instant {
        self.next
    }

    pub fn repeat(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        let fast = now.duration_since(self.start) >= Duration::from_millis(1500);
        let interval = Duration::from_millis(if fast { 50 } else { 100 });
        // Keep cadence across poll jitter, but don't replay missed steps after a stall.
        self.next += interval;
        if self.next <= now {
            self.next = now + interval;
        }
        true
    }
}

#[test]
fn controller_repeat_accelerates_without_poll_drift_or_catch_up_bursts() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut held = Held::new((), start);
    assert!(!held.repeat(at(299)));
    assert!(held.repeat(at(304)));
    for ms in (400..=1500).step_by(100) {
        assert!(!held.repeat(at(ms - 1)));
        assert!(held.repeat(at(ms)));
    }
    assert!(!held.repeat(at(1549)));
    assert!(held.repeat(at(1550)));
    assert!(held.repeat(at(3000)));
    assert!(!held.repeat(at(3001)));
}
