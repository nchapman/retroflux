//! Host observations, not host-specific pause or scheduling policy.
use super::{Application, Backend};
#[cfg(any(feature = "playback", test))]
use super::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Activity {
    pub focused: bool,
    pub visible: bool,
    pub resumed: bool,
    pub surface_ready: bool,
}

impl Activity {
    pub fn window(focused: bool, visible: bool) -> Self {
        Self {
            focused,
            visible,
            resumed: true,
            surface_ready: true,
        }
    }

    pub fn interactive(self) -> bool {
        self.focused && self.visible && self.resumed && self.surface_ready
    }
}

impl<B: Backend> Application<B> {
    /// Foregrounding resumes the worker, not necessarily the game: an open
    /// pause menu stays paused. Return whether the library needs repainting.
    pub fn set_activity(&mut self, activity: Activity) -> bool {
        let active = activity.interactive();
        if !active {
            self.reset_input();
        }
        if let Some(game) = self.game() {
            game.set_active(active);
            // The backend may finish before the next host activity event.
            // Keep the returning library suspended when the window is hidden.
            self.menu.set_active(active);
            false
        } else {
            self.set_menu_active(active)
        }
    }
}

#[derive(Default)]
pub struct WakeSources {
    /// A live controller without event notifications requires periodic sampling.
    pub poll_pad: bool,
    /// The presenter still owes the frontend a draw (including surface retry).
    pub retry_draw: bool,
}

#[cfg(any(feature = "playback", test))]
impl WakeSources {
    fn next(
        &self,
        now: Instant,
        active: bool,
        deadline: Option<Instant>,
        repeat: Option<Instant>,
    ) -> Option<Instant> {
        let retry = self.retry_draw.then(|| now + Duration::from_millis(16));
        if !active {
            return retry;
        }
        let poll = self
            .poll_pad
            .then(|| now + Duration::from_nanos(1_000_000_000 / 60));
        deadline
            .into_iter()
            .chain(repeat)
            .chain(poll)
            .chain(retry)
            .min()
    }
}

#[cfg(feature = "playback")]
impl Application<crate::playback::Game> {
    /// Compute one absolute deadline. Hosts only round to their OS wait units
    /// and may cap the wait for an unreliable wake transport.
    pub fn next_wake(
        &mut self,
        now: Instant,
        activity: Activity,
        sources: WakeSources,
    ) -> Option<Instant> {
        let active = activity.interactive();
        let deadline = if active { self.deadline() } else { None };
        let repeat = self.game().and_then(|game| game.repeat_deadline());
        sources.next(now, active, deadline, repeat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_visibility_surface_and_os_resume_are_all_required() {
        for bits in 0..16 {
            let facts = Activity {
                focused: bits & 1 != 0,
                visible: bits & 2 != 0,
                resumed: bits & 4 != 0,
                surface_ready: bits & 8 != 0,
            };
            assert_eq!(facts.interactive(), bits == 15);
        }
    }

    #[test]
    fn inactive_windows_ignore_past_deadlines_and_controller_polling() {
        let now = Instant::now();
        let mut sources = WakeSources {
            poll_pad: true,
            retry_draw: false,
        };
        assert_eq!(sources.next(now, false, Some(now), Some(now)), None);
        assert_eq!(
            sources.next(now, true, None, None),
            Some(now + Duration::from_nanos(16_666_666))
        );
        let repeat = now + Duration::from_micros(8333);
        assert_eq!(sources.next(now, true, None, Some(repeat)), Some(repeat));
        sources.retry_draw = true;
        assert_eq!(
            sources.next(now, false, Some(now), None),
            Some(now + Duration::from_millis(16))
        );
        assert_eq!(sources.next(now, true, Some(now), Some(repeat)), Some(now));
    }
}
