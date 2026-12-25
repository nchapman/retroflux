//! An interruptible deadline loop, independent of a window or graphics backend.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Instant;

/// Interruptible playback decisions. A single advance leaves playback paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackEvent<C = ()> {
    Command(C),
    Pause,
    Resume,
    Advance,
    /// Recompose the retained image without advancing emulation.
    Redraw,
    Due,
}

/// Dropping this handle also asks the owner thread to stop.
pub struct StopPlayback<C = ()> {
    requests: Sender<PlaybackEvent<C>>,
    stopped: Arc<AtomicBool>,
}

impl<C> Drop for StopPlayback<C> {
    fn drop(&mut self) {
        // Disconnection alone would deliver queued frame advances on close.
        self.stopped.store(true, Ordering::Release);
    }
}

impl<C> StopPlayback<C> {
    /// Wake the owner even during pause, preserving order with frame advances.
    pub fn command(&self, command: C) {
        let _ = self.requests.send(PlaybackEvent::Command(command));
    }

    /// Interrupt a deadline wait. An in-progress core step must return normally.
    pub fn stop(self) {
        drop(self);
    }

    pub fn set_paused(&self, paused: bool) {
        let _ = self.requests.send(if paused {
            PlaybackEvent::Pause
        } else {
            PlaybackEvent::Resume
        });
    }

    pub fn redraw(&self) {
        let _ = self.requests.send(PlaybackEvent::Redraw);
    }

    pub fn advance(&self) {
        let _ = self.requests.send(PlaybackEvent::Advance);
    }
}

/// Drive on the thread that owns the session. The step function and the session
/// need not be `Send`; only the stop handle has to cross the thread boundary.
pub struct PlaybackLoop<C = ()> {
    requests: Receiver<PlaybackEvent<C>>,
    stopped: Arc<AtomicBool>,
}

pub fn playback_loop() -> (StopPlayback, PlaybackLoop) {
    command_loop()
}

/// Like playback_loop, with application-defined commands delivered by wait.
pub fn command_loop<C>() -> (StopPlayback<C>, PlaybackLoop<C>) {
    let (tx, rx) = mpsc::channel();
    let stopped = Arc::new(AtomicBool::new(false));
    (
        StopPlayback {
            requests: tx,
            stopped: stopped.clone(),
        },
        PlaybackLoop {
            requests: rx,
            stopped,
        },
    )
}

impl<C> PlaybackLoop<C> {
    /// Wait for a command or a deadline. None as a deadline waits indefinitely
    /// while paused; a disconnected controller ends playback.
    pub fn wait(&self, deadline: Option<Instant>) -> Option<PlaybackEvent<C>> {
        let event = if let Some(deadline) = deadline {
            let wait = deadline.saturating_duration_since(Instant::now());
            match self.requests.recv_timeout(wait) {
                Ok(command) => command,
                Err(RecvTimeoutError::Timeout) => PlaybackEvent::Due,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        } else {
            self.requests.recv().ok()?
        };
        (!self.stopped.load(Ordering::Acquire)).then_some(event)
    }
}

impl PlaybackLoop {
    /// Run immediately, then at absolute deadlines supplied by the caller (e.g.
    /// [`PlaybackClock::next_deadline`](crate::PlaybackClock::next_deadline)).
    /// The `step` callback returns `Ok(None)` to end the loop successfully.
    /// Never wait on a display in the callback.
    pub fn run<E>(
        self,
        mut step: impl FnMut(Instant) -> Result<Option<Instant>, E>,
    ) -> Result<(), E> {
        let mut deadline = Some(Instant::now());
        while let Some(event) = self.wait(deadline) {
            if matches!(event, PlaybackEvent::Command(()) | PlaybackEvent::Redraw) {
                continue;
            }
            if event == PlaybackEvent::Pause {
                deadline = None;
                continue;
            }
            let Some(next) = step(Instant::now())? else {
                break;
            };
            deadline = (event != PlaybackEvent::Advance).then_some(next);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn closed_before_start_or_during_catch_up_never_steps_again() {
        let (stop, pacing) = playback_loop();
        stop.advance();
        drop(stop);
        pacing.run::<()>(|_| panic!("stepped after close")).unwrap();

        let (stop, pacing) = playback_loop();
        let mut stop = Some(stop);
        pacing
            .run::<()>(|now| {
                stop.take().expect("extra catch-up step").stop();
                Ok(Some(now))
            })
            .unwrap();
        assert!(stop.is_none());
    }

    #[test]
    fn manual_advances_remain_paused_until_explicit_resume() {
        let (control, pacing) = playback_loop();
        let mut frames = 0;
        control.advance();
        control.redraw();
        control.advance();
        control.set_paused(false);
        control.set_paused(true);
        let mut control = Some(control);
        pacing
            .run::<()>(|now| {
                frames += 1;
                if frames == 3 {
                    control.take().unwrap().stop();
                }
                Ok(Some(now + Duration::from_secs(600)))
            })
            .unwrap();
        assert_eq!(frames, 3);
    }

    #[test]
    fn stop_interrupts_a_long_deadline() {
        let (stop, pacing) = playback_loop();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            pacing
                .run::<()>(|now| {
                    tx.send("step").unwrap();
                    Ok(Some(now + Duration::from_secs(600)))
                })
                .unwrap();
            tx.send("stopped").unwrap();
        });
        assert_eq!(rx.recv().unwrap(), "step");
        stop.stop();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "stopped");
        worker.join().unwrap();
    }
}
