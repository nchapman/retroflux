//! An interruptible deadline loop, independent of a window or graphics backend.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Instant;

/// Dropping this handle also asks the owner thread to stop.
pub struct StopPlayback(Sender<()>);

impl StopPlayback {
    /// Interrupt a deadline wait. An in-progress core step must return normally.
    pub fn stop(self) {
        let _ = self.0.send(());
    }
}

/// Drive on the thread that owns the session. The step function and the session
/// need not be `Send`; only the stop handle has to cross the thread boundary.
pub struct PlaybackLoop(Receiver<()>);

pub fn playback_loop() -> (StopPlayback, PlaybackLoop) {
    let (stop, requests) = mpsc::channel();
    (StopPlayback(stop), PlaybackLoop(requests))
}

impl PlaybackLoop {
    /// Run immediately, then at absolute deadlines supplied by the caller (e.g.
    /// [`PlaybackClock::next_deadline`](crate::PlaybackClock::next_deadline)).
    /// Return `Ok(None)` after the last step. Never wait on a display here.
    pub fn run<E>(
        self,
        mut step: impl FnMut(Instant) -> Result<Option<Instant>, E>,
    ) -> Result<(), E> {
        while matches!(self.0.try_recv(), Err(TryRecvError::Empty)) {
            let Some(next) = step(Instant::now())? else {
                break;
            };
            // A late step can catch up, but check for cancellation between steps
            // even when several deadlines in a row are already in the past.
            if let Some(wait) = next.checked_duration_since(Instant::now())
                && !matches!(self.0.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
            {
                break;
            }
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
