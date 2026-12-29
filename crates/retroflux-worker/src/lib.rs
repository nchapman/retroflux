//! One ordered stream of owned batches, not a thread pool.
//!
//! Never branch on completion time unless both paths have identical guest-visible
//! results. In particular, meet the worker at an **emulated** deadline, not when
//! the host happens to finish. Use [`Worker::rest`] at public call boundaries
//! that require quiescence. Drop closes the queue and joins before returning,
//! including during unwinding. Jobs must terminate without help from the caller.
//!
//! ```
//! use retroflux_worker::{Mode, Worker};
//! // Lend the canvas and a batch of commands; get both allocations back.
//! let mut draw = Worker::new("draw", Mode::Auto, |(pixels, commands): &mut (Vec<u8>, Vec<usize>)| {
//!     for index in commands.drain(..) { pixels[index] = 255; }
//! });
//! draw.submit((vec![0; 2], vec![1]))?;
//! let (pixels, commands) = draw.receive()?;
//! assert_eq!(pixels, [0, 255]);
//! assert!(commands.is_empty());
//! # Ok::<(), retroflux_worker::Stopped>(())
//! ```

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Host scheduling policy. A failed spawn always falls back to inline work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Spawn only with more than one available CPU.
    #[default]
    Auto,
    /// Never spawn, even on a multi-core machine.
    Inline,
    /// Try even on a single CPU (e.g. tests or a host with its own CPU budget).
    Thread,
}

/// A job panicked. Discard the worker and invalidate the affected machine state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worker stopped")
    }
}
impl std::error::Error for Stopped {}

type Action<B> = Box<dyn FnMut(&mut B) + Send>;

struct Thread<B> {
    requests: Sender<B>,
    results: Receiver<B>,
    handle: JoinHandle<()>,
}

enum Runner<B> {
    Inline(Action<B>, VecDeque<B>),
    Background(Thread<B>),
    Failed,
}

/// Each submission yields exactly one result in order, or a terminal error.
/// The caller bounds the queue by recycling a fixed number of batches. The
/// closure can retain private scratch or persistent state between batches.
#[must_use]
pub struct Worker<B> {
    runner: Runner<B>,
    pending: usize,
    waited: Duration,
}

impl<B> Worker<B> {
    /// Create a worker. Transfer the closure only *after* successful spawn so
    /// captured state is still available if the OS refuses a thread.
    pub fn new(name: &str, mode: Mode, action: impl FnMut(&mut B) + Send + 'static) -> Self
    where
        B: Send + 'static,
    {
        let spawn = match mode {
            Mode::Inline => false,
            Mode::Thread => true,
            Mode::Auto => thread::available_parallelism().is_ok_and(|n| n.get() > 1),
        };
        let action: Action<B> = Box::new(action);
        let mut worker = Self {
            runner: Runner::Failed,
            pending: 0,
            waited: Duration::ZERO,
        };
        if spawn && !name.contains('\0') {
            let (start, init) = mpsc::channel::<Action<B>>();
            let (requests, inbox) = mpsc::channel::<B>();
            let (out, results) = mpsc::channel();
            if let Ok(handle) = thread::Builder::new().name(name.into()).spawn(move || {
                let Ok(mut run) = init.recv() else { return };
                for mut batch in inbox {
                    run(&mut batch);
                    if out.send(batch).is_err() {
                        break;
                    }
                }
            }) {
                worker.runner = Runner::Background(Thread {
                    requests,
                    results,
                    handle,
                });
                // A disconnected worker is reported by submit/receive.
                let _ = start.send(action);
                return worker;
            }
        }
        worker.runner = Runner::Inline(action, VecDeque::new());
        worker
    }

    /// Whether work can overlap the caller (e.g. speculative prefetch).
    pub fn threaded(&self) -> bool {
        matches!(self.runner, Runner::Background(_))
    }

    /// Number of batches not yet reclaimed, including completed jobs.
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Hand off a batch. Inline work runs here, not at the deadline.
    pub fn submit(&mut self, mut batch: B) -> Result<(), Stopped> {
        match &mut self.runner {
            Runner::Inline(run, ready) => {
                if catch_unwind(AssertUnwindSafe(|| run(&mut batch))).is_err() {
                    self.runner = Runner::Failed;
                    return Err(Stopped);
                }
                ready.push_back(batch);
            }
            Runner::Background(t) => t.requests.send(batch).map_err(|_| Stopped)?,
            Runner::Failed => return Err(Stopped),
        }
        self.pending += 1;
        Ok(())
    }

    /// Meet the oldest outstanding batch. A panic disconnects the channel;
    /// there is no second sender to keep a blocked caller asleep.
    ///
    /// # Panics
    /// If no batch is outstanding.
    pub fn receive(&mut self) -> Result<B, Stopped> {
        if matches!(self.runner, Runner::Failed) {
            return Err(Stopped);
        }
        assert!(self.pending > 0, "receive without a submission");
        let batch = match &mut self.runner {
            Runner::Inline(_, ready) => ready.pop_front().unwrap(),
            Runner::Background(t) => match t.results.try_recv() {
                Ok(batch) => batch,
                Err(mpsc::TryRecvError::Disconnected) => return Err(Stopped),
                Err(mpsc::TryRecvError::Empty) => {
                    let start = Instant::now();
                    let result = t.results.recv();
                    self.waited += start.elapsed();
                    result.map_err(|_| Stopped)?
                }
            },
            Runner::Failed => unreachable!(),
        };
        self.pending -= 1;
        Ok(batch)
    }

    /// Wait for every submitted batch and reclaim its buffers.
    pub fn rest(&mut self, mut reclaim: impl FnMut(B)) -> Result<(), Stopped> {
        if matches!(self.runner, Runner::Failed) {
            return Err(Stopped);
        }
        while self.pending > 0 {
            reclaim(self.receive()?);
        }
        Ok(())
    }

    /// Take the accumulated time waiting for results that were not ready.
    pub fn take_wait(&mut self) -> Duration {
        std::mem::take(&mut self.waited)
    }
}

impl<B> Drop for Worker<B> {
    fn drop(&mut self) {
        if let Runner::Background(t) = std::mem::replace(&mut self.runner, Runner::Failed) {
            drop(t.requests);
            // Results are unbounded, so even a busy worker can finish. Failure
            // is observable via receive/rest; never double-panic in Drop.
            let _ = t.handle.join();
        }
    }
}

#[cfg(test)]
mod tests;
