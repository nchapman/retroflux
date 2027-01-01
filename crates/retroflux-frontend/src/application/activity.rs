//! Host observations, not host-specific pause or scheduling policy.
use super::{Application, Backend, Button, Held, Instant, Pad, Presentation};
use std::time::Duration;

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
    /// A lost input stream cancels gestures and releases gameplay controls.
    /// It isn't a physical sample that can clear the library's return barrier.
    pub fn reset_event_input(&mut self, send: impl FnOnce(&mut B, Pad) -> bool) -> bool {
        self.reset_input();
        self.game().is_some_and(|game| send(game, Pad::default()))
    }

    /// Retire a stopped backend before sampling the returning library or
    /// presenting another frame. A hidden window may have no presenter.
    pub fn finish_if_ready(
        &mut self,
        presenter: Option<&mut impl Presentation>,
        finished: impl FnOnce(&B) -> bool,
    ) -> bool {
        if !self.game.as_ref().is_some_and(finished) {
            return false;
        }
        self.finished(presenter);
        true
    }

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

    /// A library wake drains completions; the resulting damage decides whether
    /// to paint. Gameplay timers, in contrast, advance only during a draw.
    pub fn update(&mut self) -> bool {
        if self.playing() {
            let now = Instant::now();
            self.menu.active() && self.game_deadline().is_some_and(|due| due <= now)
        } else {
            self.menu.update()
        }
    }

    fn game_deadline(&mut self) -> Option<Instant> {
        let screen = self.game.as_mut()?.screen()?;
        let power = screen
            .menu_open()
            .then(|| self.menu.power.deadline())
            .flatten();
        screen.deadline().into_iter().chain(power).min()
    }

    pub(super) fn deadline(&mut self, now: Instant) -> Option<Instant> {
        if self.playing() {
            return self.game_deadline();
        }
        let repeat = self
            .held
            .as_ref()
            .filter(|held| repeats(held.button))
            .map(Held::deadline);
        self.menu.deadline_at(now).into_iter().chain(repeat).min()
    }
}

pub(super) fn repeats(button: Button) -> bool {
    use Button::*;
    matches!(button, Up | Down | Left | Right | L | R | L2 | R2)
}

#[derive(Clone, Copy, Default)]
pub struct WakeSources {
    /// A live controller without event notifications requires periodic sampling.
    pub poll_pad: bool,
    /// An asynchronous OS redraw already covers the current game timers.
    pub draw_queued: bool,
    /// The presenter still owes the frontend a draw (including surface retry).
    pub retry_draw: bool,
}

impl<B: Backend> Application<B> {
    /// Event-driven pads already delivered each edge. Only a held pause
    /// control needs another sample during gameplay; the library also has a
    /// release barrier to service on return.
    pub fn sample_pad(&self, now: Instant, activity: Activity, polled_input: bool) -> bool {
        activity.interactive()
            && (polled_input
                || self
                    .game
                    .as_ref()
                    .is_none_or(|game| game.repeat_deadline().is_some_and(|due| due <= now)))
    }

    /// Compute one absolute deadline. Hosts only round to their OS wait units
    /// and may cap the wait for an unreliable wake transport.
    pub fn next_wake(
        &mut self,
        now: Instant,
        activity: Activity,
        sources: WakeSources,
    ) -> Option<Instant> {
        let retry = sources.retry_draw.then(|| now + Duration::from_millis(16));
        if !activity.interactive() {
            return retry;
        }
        // A game timer advances at presentation, not at request_redraw. Do
        // not busy-wait on the same expired timer while the OS owes a draw.
        // Library updates and controller repeats still need their own turns.
        let deadline = if sources.draw_queued && self.playing() {
            None
        } else {
            self.deadline(now)
        };
        let poll = sources
            .poll_pad
            .then(|| now + Duration::from_nanos(1_000_000_000 / 60));
        deadline
            .into_iter()
            .chain(self.game.as_ref().and_then(Backend::repeat_deadline))
            .chain(poll)
            .chain(retry)
            .min()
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
}
