//! One ordered stream of owned batches, not a thread pool.
//!
//! Never branch on completion time unless both paths have identical guest-visible
//! results. In particular, meet the worker at an **emulated** deadline, not when
//! the host happens to finish. Use [`Worker::rest`] at public call boundaries
//! that require quiescence.
//!
//! # Recycle a bounded set of buffers
//!
//! The queue has no built-in limit. Here the caller lends at most two rows,
//! reclaims the oldest before submitting a third, then drains the last rows
//! in order. `Vec::append` empties a row without freeing its storage.
//!
//! ```
//! use retroflux_worker::{Mode, Worker};
//!
//! for mode in [Mode::Inline, Mode::Thread] {
//!     let mut draw = Worker::new("rows", mode, |row: &mut Vec<u8>| {
//!         for pixel in row { *pixel *= 2; }
//!     });
//!     let mut frame = Vec::new();
//!     for shade in 1..=4 {
//!         let mut row = if draw.pending() == 2 {
//!             let mut row = draw.receive()?;
//!             frame.append(&mut row);
//!             row
//!         } else {
//!             Vec::with_capacity(2)
//!         };
//!         row.extend([shade; 2]);
//!         draw.submit(row)?;
//!     }
//!     draw.rest(|mut row| frame.append(&mut row))?;
//!     assert_eq!(draw.pending(), 0);
//!     assert_eq!(frame, [2, 2, 4, 4, 6, 6, 8, 8]);
//! }
//! # Ok::<(), retroflux_worker::Stopped>(())
//! ```
//!
//! # Shutdown and cancellation
//!
//! Drop closes the queue and joins the thread, even during unwinding. Unless
//! the action panics, queued jobs run to completion. Drop discards unreclaimed
//! results and does not report failure.
//! Jobs must terminate without help from the caller, which may be waiting in
//! `submit` (inline), `receive` or Drop.
//!
//! To cancel speculative work, have the action check a shared flag and mark
//! skipped batches. Set the flag **before** calling [`Worker::rest`], reclaim
//! even the skipped buffers, then clear it. Drop alone does not cancel work.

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

/// The action panicked or the worker disconnected. This is a terminal failure.
/// Return recoverable errors in the batch instead.
///
/// Discard the worker. Lent state and outstanding batches may be lost. If the
/// work was speculative, discard partial results and replay from retained
/// inputs. Otherwise invalidate the affected machine state.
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
    /// Create a worker. If `name` contains a NUL byte or spawning fails, the
    /// same closure runs inline with its captured state intact.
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

    /// Successful submissions minus successful receives (including those in
    /// [`rest`](Self::rest)). Counts queued, running and completed batches,
    /// even inline. This is not a readiness check. After [`Stopped`], the count
    /// can include lost batches; do not wait for it to reach zero.
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Hand off a batch. This consumes the batch even on `Err`.
    ///
    /// Inline work runs here. If the action unwinds, this returns [`Stopped`]
    /// and discards any unreclaimed results. On a thread, `Ok` means queued,
    /// not completed: a panic can surface on a later submission or receive.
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

    /// Wait for and reclaim the oldest outstanding batch. If the thread panics,
    /// earlier results are still delivered in order before [`Stopped`].
    ///
    /// # Panics
    /// Calling without an outstanding batch can panic.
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

    /// Drain outstanding batches in submission order, leaving the worker reusable
    /// on success. `rest(drop)` waits without keeping the results.
    ///
    /// This is not transactional: `reclaim` may already have run for a prefix
    /// when a later receive returns [`Stopped`]. Its effects are not rolled back.
    /// If the results must be applied together, stage them until `rest` succeeds.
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
