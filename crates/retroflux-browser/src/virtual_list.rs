//! Opt-in, SQL-only All Games browsing. [`crate::Browser::indexed`] shares this worker.
//!
//! Prepare a working catalog and its index separately. Submit a [`Request`] on
//! navigation, then call [`VirtualList::poll`] each tick while loading. Keep the
//! last screen for display, not for resolving a selection by its old offset.
//!
//! RetroArch 4e43908, menu/menu_displaylist.c:6587–6595,6726–6742 restores
//! identity and rejects obsolete staged lists. Here only a screen crosses the
//! thread boundary, not a staged copy of the entire list.

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use retroflux_library::{AllGamesView, Catalog, Game, GameCard};

/// One desired result. Every request supersedes all earlier requests.
#[derive(Debug)]
pub enum Request {
    /// A screen starting at this zero-based offset, empty past the end.
    Show(usize),
    /// A screen starting at a saved identity, not its former position.
    Restore {
        /// System identifier.
        system: String,
        /// Path relative to the system directory.
        path: PathBuf,
    },
    /// Full details by card identity, even if the list has since reordered.
    Detail(GameCard),
}

/// An owned result from a single catalog revision.
#[derive(Debug)]
pub enum Reply {
    /// Visible rows only. The view retains the surrounding window on the worker.
    Screen {
        /// Catalog revision for these offsets.
        revision: i64,
        /// Number of games in this revision.
        total: usize,
        /// Zero-based offset requested or resolved by identity.
        first: usize,
        /// At most the configured screen size.
        cards: Vec<GameCard>,
    },
    /// The restored identity is absent. No replacement row was selected.
    Missing,
    /// Full selected game, ready for the caller to inspect.
    Detail(Box<Game>),
}

fn read(view: &mut AllGamesView, request: Request) -> io::Result<Reply> {
    let first = match request {
        Request::Show(first) => first,
        Request::Restore { system, path } => match view.position(&system, &path)? {
            Some(first) => first,
            None => return Ok(Reply::Missing),
        },
        Request::Detail(card) => return Ok(Reply::Detail(Box::new(view.game(&card)?))),
    };
    Ok(Reply::Screen {
        revision: view.revision(),
        total: view.len(),
        first,
        cards: view.show(first)?.to_vec(),
    })
}

struct Job<Q> {
    reopen: bool,
    request: Q,
}

/// Single-owner, nonblocking request/poll handle. Dropping it disconnects the
/// worker without waiting. Use [`Self::shutdown`] for an explicit handoff.
pub struct VirtualList(Worker<Request, Reply>);

pub(super) struct Worker<Q, R> {
    requests: tokio::sync::mpsc::Sender<Job<Q>>,
    results: Receiver<io::Result<R>>,
    worker: Receiver<thread::Result<()>>,
    active: bool,
    pending: Option<Job<Q>>,
}

impl VirtualList {
    /// Start an idle worker. The first request opens the view using the indexed
    /// extension policy and `screen` size (1..=256). Open errors arrive via poll.
    pub fn new(catalog: Catalog, extensions: &[&str], screen: usize) -> io::Result<Self> {
        Worker::new(catalog, extensions, screen, read).map(Self)
    }

    /// Replace any outstanding request, including a reply not yet polled.
    pub fn request(&mut self, request: Request) {
        self.0.submit(request, false);
    }

    /// Discard the old view before serving this or any superseding request.
    /// Use after known edits or a `WouldBlock` result. Prefer restoring by
    /// identity because offsets are meaningful only within one revision.
    pub fn reopen(&mut self, request: Request) {
        self.0.submit(request, true);
    }

    /// Whether the caller should keep polling.
    pub fn loading(&self) -> bool {
        self.0.active
    }

    /// Advance queued work and return only the latest reply, once. `None`
    /// means idle or still loading. A missing index or mismatched extension
    /// policy yields `NotFound`; this worker never performs maintenance.
    pub fn poll(&mut self) -> Option<io::Result<Reply>> {
        self.0.poll()
    }

    /// Cancel pending work and **wait** for any active read to finish and the
    /// worker to release its catalog. Call off the UI thread before handoff.
    pub fn shutdown(self) -> thread::Result<()> {
        self.0.shutdown()
    }
}

impl<Q: Send + 'static, R: Send + 'static> Worker<Q, R> {
    pub(super) fn new(
        catalog: Catalog,
        extensions: &[&str],
        screen: usize,
        read: fn(&mut AllGamesView, Q) -> io::Result<R>,
    ) -> io::Result<Self> {
        let extensions: Vec<String> = extensions.iter().map(|s| s.to_string()).collect();
        let mut view = None;
        Self::spawn(super::Wake::default(), move |request, reopen| {
            if reopen {
                view = None;
            }
            let current = match view {
                Some(ref mut current) => current,
                None => {
                    let extensions: Vec<_> = extensions.iter().map(String::as_str).collect();
                    view.insert(catalog.all_games_view(&extensions, screen)?)
                }
            };
            read(current, request)
        })
    }

    pub(super) fn spawn(
        wake: super::Wake,
        mut run: impl FnMut(Q, bool) -> io::Result<R> + Send + 'static,
    ) -> io::Result<Self> {
        let (requests, mut jobs) = tokio::sync::mpsc::channel::<Job<Q>>(1);
        let (results_tx, results) = mpsc::channel();
        let (done, worker) = mpsc::channel();
        // Move the sole view owner onto the blocking pool only while reading.
        // While idle a list holds neither a thread nor a pool permit.
        wake.handle()?.clone().spawn(async move {
            while let Some(job) = jobs.recv().await {
                match tokio::task::spawn_blocking(move || {
                    let result = run(job.request, job.reopen);
                    (run, result)
                })
                .await
                {
                    Ok((owner, result)) => {
                        run = owner;
                        if results_tx.send(result).is_err() {
                            break;
                        }
                        wake.post();
                    }
                    Err(error) => {
                        drop(results_tx);
                        wake.post();
                        let _ =
                            done.send(Err(error.try_into_panic().unwrap_or_else(|e| Box::new(e))));
                        return;
                    }
                }
            }
            // Releasing the view may close SQLite on slow storage. Signal
            // disconnection only after that work has finished.
            let closed = tokio::task::spawn_blocking(move || drop(run)).await;
            drop(results_tx);
            let _ =
                done.send(closed.map_err(|e| e.try_into_panic().unwrap_or_else(|e| Box::new(e))));
        });
        Ok(Self {
            requests,
            results,
            worker,
            active: false,
            pending: None,
        })
    }

    pub(super) fn submit(&mut self, request: Q, reopen: bool) {
        let reopen = reopen || self.pending.as_ref().is_some_and(|job| job.reopen);
        self.pending = Some(Job { reopen, request });
        if !self.active {
            self.dispatch();
        }
    }

    fn dispatch(&mut self) {
        // Never dispatch a second job until its predecessor's reply is taken.
        // Thus neither channel can fill behind a slow consumer. A disconnected
        // worker is reported by poll through the result channel.
        self.active = true;
        let _ = self.requests.try_send(self.pending.take().unwrap());
    }

    pub(super) fn poll(&mut self) -> Option<io::Result<R>> {
        if !self.active {
            return None;
        }
        let result = match self.results.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "All Games worker stopped",
                ))
            }
            Ok(_) if self.pending.is_some() => {
                self.dispatch();
                return None;
            }
            Ok(result) => result,
        };
        self.active = false;
        Some(result)
    }

    pub(super) fn stop_until(self, deadline: std::time::Instant) -> io::Result<()> {
        drop(self.requests);
        // Disconnection follows release of the catalog, even if the last
        // result hadn't been polled yet.
        loop {
            match self
                .results
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "index shutdown"));
                }
            }
        }
    }

    pub(super) fn shutdown(self) -> thread::Result<()> {
        drop(self.requests);
        drop(self.results);
        self.worker
            .recv()
            .unwrap_or_else(|error| Err(Box::new(error)))
    }
}

#[cfg(test)]
mod tests;
