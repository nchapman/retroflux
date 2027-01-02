//! Host observations, not host-specific pause or scheduling policy.
use super::{Application, Backend, Button, Held, Instant, Pad, Presentation};
#[cfg(feature = "playback")]
use crate::playback::Checkpoint;
#[cfg(feature = "playback")]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};
use std::time::Duration;

#[cfg(feature = "playback")]
pub(super) struct Doze {
    resume: bool,
    deep: bool,
    disk: bool,
    ready: Arc<AtomicBool>,
}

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
        #[cfg(feature = "playback")]
        if active && self.doze.is_some() {
            return false;
        }
        self.inactive = !active;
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
        let now = Instant::now();
        let expired = self
            .menu
            .power
            .warning
            .take_if(|(_, until)| now >= *until)
            .is_some();
        if self.playing() {
            let levels = self.menu.live_levels() && self.menu.poll_levels(now);
            // A pushed reading wakes Pause without scheduling an emulation
            // frame. While playing, leave the latest sample for the next menu.
            let header = self
                .game
                .as_mut()
                .and_then(Backend::screen)
                .is_some_and(|screen| {
                    screen.menu_open()
                        && (self.menu.power.drain()
                            || screen.pause_clock().is_some_and(|due| now >= due))
                });
            self.menu.active()
                && (expired
                    || levels
                    || header
                    || self.game_deadline().is_some_and(|due| due <= now))
        } else {
            if expired {
                self.menu.repaint();
            }
            self.menu.update() || expired
        }
    }

    fn game_deadline(&mut self) -> Option<Instant> {
        let screen = self.game.as_mut()?.screen()?;
        let power = screen
            .menu_open()
            .then(|| self.menu.power.deadline())
            .flatten();
        let device = self
            .menu
            .live_levels()
            .then(|| self.menu.level_deadline())
            .flatten();
        screen
            .deadline()
            .into_iter()
            .chain(power)
            .chain(device)
            .min()
    }

    pub(super) fn deadline(&mut self, now: Instant) -> Option<Instant> {
        let warning = self.menu.power.warning.as_ref().map(|(_, until)| *until);
        if self.playing() {
            return self.game_deadline().into_iter().chain(warning).min();
        }
        let repeat = self
            .held
            .as_ref()
            .filter(|held| repeats(held.button))
            .map(Held::deadline);
        self.menu
            .deadline_at(now)
            .into_iter()
            .chain(repeat)
            .chain(warning)
            .min()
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
        // The visible header owns a wall-clock tick, independent of worker
        // deadlines. A queued presentation will sample the current minute.
        let clock = if sources.draw_queued {
            None
        } else if self.playing() {
            self.game
                .as_mut()
                .and_then(Backend::screen)
                .and_then(|screen| screen.pause_clock())
        } else {
            self.menu.clock
        };
        let poll = sources
            .poll_pad
            .then(|| now + Duration::from_nanos(1_000_000_000 / 60));
        deadline
            .into_iter()
            .chain(self.game.as_ref().and_then(Backend::repeat_deadline))
            .chain(clock)
            .chain(poll)
            .chain(retry)
            .min()
    }
}

#[cfg(feature = "playback")]
impl Application<crate::playback::Game> {
    /// Refuse unsafe transitions without changing activity. Once accepted,
    /// keep the host inhibited (including input and rendering) until wake or
    /// cancellation. Only an explicit Ok from the worker is a checkpoint.
    /// Unlike RetroArch 69a4f0e runloop.c:6540-6600, restoring focus must
    /// never toggle away a pause imposed by a power transition.
    pub fn prepare_sleep(&mut self) -> Option<Receiver<Result<(), String>>> {
        if self.sleep_busy(false) {
            return None;
        }
        self.set_activity(Activity::window(false, false));
        Some(self.checkpoint(Checkpoint::Sleep))
    }

    fn sleep_busy(&mut self, disk: bool) -> bool {
        // A restored Pause has no game frame yet. Only the durable barrier
        // can also verify that the worker finished that restore.
        let cold_pause = disk && self.game().is_some_and(|game| game.menu_open());
        self.inactive
            || self.setup_visible()
            || self.menu.sleep_busy(self.playing())
            || matches!(self.session, super::LibrarySession::AwaitingFrame { cold } if !cold || !cold_pause)
            || self
                .game()
                .is_some_and(|game| game.transitioning() || game.finished())
    }

    /// Keep the checkpoint's Pause menu on wake, even for a quick second tap.
    /// Select before the first doze; this does not affect ordinary focus changes.
    pub fn require_resume_after_wake(&mut self) {
        self.pause_on_wake = true;
    }

    /// Inhibit the UI but pause through the menu, leaving healthy audio open
    /// and silent. This save barrier is NOT permission for kernel suspend.
    pub fn begin_doze(&mut self) -> Option<Receiver<Result<(), String>>> {
        self.doze(false)
    }

    /// The selection is only valid after the worker confirms the paired barrier.
    pub fn begin_durable_doze(&mut self) -> Option<(String, Receiver<Result<(), String>>)> {
        let selection = self.sleep_selection()?;
        Some((selection, self.doze(true)?))
    }

    fn doze(&mut self, disk: bool) -> Option<Receiver<Result<(), String>>> {
        // A queued load/reset could otherwise dismiss a manual pause on redraw.
        if self.sleep_busy(disk) || self.game().is_some_and(|game| game.resume_pending()) {
            return None;
        }
        let entered_pause = self.game().is_some_and(|game| game.running());
        self.inactive = true;
        self.reset_input();
        if !self.playing() {
            self.set_menu_active(false);
        }
        let ready = Arc::default();
        self.doze = Some(Doze {
            resume: entered_pause && !self.pause_on_wake,
            deep: false,
            disk,
            ready: Arc::clone(&ready),
        });
        Some(self.checkpoint(Checkpoint::Warm {
            ready,
            entered_pause,
            disk,
        }))
    }

    /// The host owns the grace timer. Require a successful warm barrier and
    /// use a distinct completion flag so a late reply cannot authorize wake.
    pub fn deepen_doze(&mut self) -> Option<Receiver<Result<(), String>>> {
        let doze = self.doze.as_mut()?;
        if doze.deep || !doze.ready.load(Ordering::Acquire) {
            return None;
        }
        doze.deep = true;
        doze.ready = Arc::default();
        let kind = Checkpoint::Deep {
            ready: Arc::clone(&doze.ready),
            disk: doze.disk,
        };
        self.set_activity(Activity::window(false, false));
        Some(self.checkpoint(kind))
    }

    fn checkpoint(&mut self, kind: Checkpoint) -> Receiver<Result<(), String>> {
        if let Some(game) = self.game() {
            return game.checkpoint(kind);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        kind.succeeded();
        let _ = tx.send(Ok(()));
        rx
    }

    /// Restore after cancellation or failure without dismissing Pause.
    pub fn restore(&mut self, activity: Activity) {
        self.doze = None;
        self.reset_input();
        self.set_activity(activity);
    }

    /// Only a confirmed user wake after neutral input may undo our pause.
    pub fn wake_doze(&mut self, activity: Activity) -> bool {
        let Some(doze) = self.doze.take() else {
            return false;
        };
        self.restore(activity);
        if activity.interactive()
            && doze.resume
            && doze.ready.load(Ordering::Acquire)
            && let Some(game) = self.game()
            && game.menu_open()
            && !game.finished()
        {
            game.menu_key(crate::pause::Key::Toggle);
        }
        true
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
