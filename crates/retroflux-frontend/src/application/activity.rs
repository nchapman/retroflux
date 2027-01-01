//! Host observations, not host-specific pause or scheduling policy.
use super::{Application, Backend};
#[cfg(any(feature = "playback", test))]
use super::{Duration, Instant};
#[cfg(feature = "playback")]
use crate::playback::Checkpoint;
#[cfg(feature = "playback")]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};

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
