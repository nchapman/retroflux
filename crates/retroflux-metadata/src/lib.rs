//! Session-owned acquisition of missing game information and static artwork.
//! See docs/metadata-service.md. Pass clones of the *same* catalog to all writers.
mod client;

#[cfg(feature = "metadata-bench")]
#[doc(hidden)]
pub static PEAK_QUEUED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
mod jobs;
mod queue;
pub mod raster;
mod session;
mod store;
#[cfg(test)]
mod tests;

#[cfg(feature = "metadata-bench")]
#[doc(hidden)]
pub use client::bench::run as run_metadata_benchmark;

use retroflux_library::{Catalog, Enrichment, Game};
use serde::{Deserialize, Serialize};
use session::Event;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Scoped is the safe default for an embedder: no scan or saved jobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Scoped,
    /// Restore and accept explicit downloads, without a speculative scan.
    Jobs,
    /// Also run one low-priority pass over the physical library.
    Library,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    System(String),
    Library,
}

pub type JobId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Paused,
    /// Inspect `failed` and `discovery_errors` for partial results.
    Finished,
    Cancelled,
}

/// Counts are for this pass. After restart, rediscover files and count prior
/// successful downloads as present rather than relying on a stale directory index.
#[derive(Clone, Debug)]
pub struct Progress {
    pub id: JobId,
    pub scope: Scope,
    pub status: Status,
    pub discovered: usize,
    pub present: usize,
    pub downloaded: usize,
    pub unmatched: usize,
    pub failed: usize,
    pub discovery_errors: usize,
}

/// Only a text commit carries descriptive fields. Artwork may be recovered
/// long after the discovery snapshot was taken.
#[derive(Debug)]
pub struct Change {
    pub path: PathBuf,
    pub descriptions: Option<Game>,
    pub artwork: bool,
}

pub type Match = (Enrichment, Option<String>);

/// A trusted provider returns one exact match (or miss) per stem and validates
/// image locations and image bytes, including locations recovered from disk.
pub trait Provider: Clone + Send + 'static {
    /// One-time discovery without filenames. Return to the scheduler before
    /// starting any request that discloses a game name.
    fn prepare(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn identify(&mut self, system: &str, stems: &[&str]) -> io::Result<Vec<Option<Match>>>;
    fn artwork(&self, path: &str) -> io::Result<Vec<u8>>;
}

impl Provider for client::Client {
    fn prepare(&mut self) -> io::Result<()> {
        self.load_systems()
            .map_err(|_| io::Error::other("system discovery failed"))
    }

    fn identify(&mut self, system: &str, stems: &[&str]) -> io::Result<Vec<Option<Match>>> {
        self.identify_games(system, stems)
            .map_err(|_| io::Error::other("metadata request failed"))
    }

    fn artwork(&self, path: &str) -> io::Result<Vec<u8>> {
        self.artwork(path)
            .map_err(|_| io::Error::other("artwork request failed"))
    }
}

/// Nonblocking submission. The reply acknowledges the durable change, not the
/// completion of the download. UI callers should use `try_recv`.
pub type Reply = mpsc::Receiver<io::Result<JobId>>;

enum Command {
    Download(Scope),
    Pause(JobId, bool),
    Cancel(JobId),
}

// Only mailboxes and snapshots cross this lock. Never hold it across I/O.
#[derive(Default)]
struct Mailbox {
    notify: Option<Arc<dyn Fn() + Send + Sync>>,
    initialized: bool,
    closed: bool,
    active: bool,
    upgrade: bool,
    viewport: Option<(Vec<Game>, Instant)>,
    pending: bool,
    deadline: Option<Instant>,
    changes: Vec<Change>,
    recovery_error: Option<io::ErrorKind>,
    overflow: bool,
    progress: Vec<Progress>,
    error: Option<io::ErrorKind>,
}

pub struct Service {
    coordinator: Option<mpsc::Receiver<io::Result<()>>>,
    shared: Arc<Mutex<Mailbox>>,
    send: mpsc::SyncSender<Event>,
    paths: Vec<PathBuf>,
    settle: Duration,
    mode: Mode,
    next_drain: Instant,
}

impl Service {
    /// `root` and `base` are the catalog's physical ROM root and trusted local
    /// application directory. No disk or network work runs on the caller.
    pub fn new(
        catalog: Catalog,
        root: PathBuf,
        base: PathBuf,
        extensions: Arc<[String]>,
        mode: Mode,
    ) -> io::Result<Self> {
        Self::with_provider(
            catalog,
            root,
            base,
            extensions,
            mode,
            client::Client::default(),
            Duration::from_millis(300),
            Duration::from_secs(60),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_provider(
        catalog: Catalog,
        root: PathBuf,
        base: PathBuf,
        extensions: Arc<[String]>,
        mode: Mode,
        provider: impl Provider,
        settle: Duration,
        retry: Duration,
    ) -> io::Result<Self> {
        let shared = Arc::new(Mutex::new(Mailbox {
            active: true,
            ..Mailbox::default()
        }));
        let (send, receive) = mpsc::sync_channel(32);
        let mailbox = shared.clone();
        let sender = send.clone();
        let (finished, coordinator) = mpsc::channel();
        std::thread::Builder::new()
            .name("metadata-service".into())
            .spawn(move || {
                let result = session::run(
                    session::Config {
                        catalog,
                        root,
                        base,
                        extensions,
                        mode,
                        retry,
                    },
                    shared.clone(),
                    send,
                    receive,
                    provider,
                );
                if let Err(error) = &result {
                    let mut state = shared.lock().unwrap();
                    state.error = Some(error.kind());
                    state.closed = true;
                    state.pending = false;
                    state.deadline = None;
                    let notify = state.notify.clone();
                    drop(state);
                    if let Some(wake) = notify {
                        wake();
                    }
                }
                let _ = finished.send(result);
            })?;
        Ok(Self {
            coordinator: Some(coordinator),
            shared: mailbox,
            send: sender,
            paths: vec![],
            settle,
            mode,
            next_drain: Instant::now() + Duration::from_millis(500),
        })
    }

    /// Stop dispatch and wait for final publication and release of the coordinator's
    /// catalog clone. Call off the UI thread. In-flight HTTP requests stay detached.
    /// Ordinary drop signals the same stop without waiting.
    /// A timeout leaves the lease with the coordinator until it actually exits.
    pub fn shutdown(self) -> io::Result<()> {
        self.begin_shutdown()
            .recv_timeout(Duration::from_secs(2))
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "metadata shutdown timed out")
                }
                mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::other("metadata worker panicked")
                }
            })?
    }

    /// Request shutdown without blocking. The receiver reports final publication
    /// after the coordinator has released its catalog and lease.
    pub fn begin_shutdown(mut self) -> mpsc::Receiver<io::Result<()>> {
        self.stop();
        self.coordinator.take().unwrap()
    }

    fn stop(&self) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.wake();
    }

    #[cfg(feature = "metadata-bench")]
    #[doc(hidden)]
    pub fn finish_sweep(self) -> io::Result<()> {
        self.begin_shutdown()
            .recv()
            .map_err(|_| io::Error::other("metadata worker panicked"))?
    }

    /// Replace current demand, in priority order. Unchanged frames don't defer work.
    pub fn viewport(&mut self, mut games: Vec<Game>) {
        games.truncate(queue::MAX_VIEW);
        if games.iter().map(|g| &g.path).eq(&self.paths) {
            return;
        }
        self.paths = games.iter().map(|g| g.path.clone()).collect();
        let mut state = self.shared.lock().unwrap();
        if state.closed {
            return;
        }
        state.pending = !games.is_empty();
        // Startup, disk preflight and publication can hold the coordinator.
        // Time already spent waiting counts toward this layout’s scroll delay.
        state.viewport = Some((games, Instant::now() + self.settle));
        self.wake();
    }

    pub fn set_active(&mut self, active: bool) {
        let mut state = self.shared.lock().unwrap();
        if state.active != active {
            state.active = active;
            self.wake();
        }
    }

    pub fn enable_library(&mut self) {
        if self.mode != Mode::Library {
            self.mode = Mode::Library;
            self.shared.lock().unwrap().upgrade = true;
            self.wake();
        }
    }

    fn wake(&self) {
        // A full channel already guarantees the coordinator will check its inbox.
        let _ = self.send.try_send(Event::Wake);
    }

    /// Notify the UI when a batch or terminal error is ready to drain.
    /// The callback must be nonblocking; it never runs under the mailbox lock.
    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let wake = Arc::new(wake);
        let mut state = self.shared.lock().unwrap();
        state.notify = Some(wake.clone());
        if !state.changes.is_empty() || state.error.is_some() {
            drop(state);
            wake();
        }
    }

    pub fn pending(&self) -> bool {
        let state = self.shared.lock().unwrap();
        state.active && (state.pending || !state.changes.is_empty())
    }

    pub fn deadline(&self) -> Option<Instant> {
        let state = self.shared.lock().unwrap();
        if !state.active || state.closed {
            return None;
        }
        // Hosts may sleep until an absolute deadline. Drain background-only
        // changes at most twice a second rather than treating an entire job
        // as a foreground load. The final undrained result also needs a wake.
        let scanning = self.mode != Mode::Scoped
            && (!state.initialized
                || state.upgrade
                || state.progress.iter().any(|p| p.status == Status::Running));
        state
            .deadline
            .into_iter()
            .chain((scanning || !state.changes.is_empty()).then_some(self.next_drain))
            .min()
    }

    pub fn changes(&mut self) -> Vec<Change> {
        self.next_drain = Instant::now() + Duration::from_millis(500);
        std::mem::take(&mut self.shared.lock().unwrap().changes)
    }

    /// A slow consumer should refresh its listing rather than replay a partial log.
    pub fn take_overflow(&mut self) -> bool {
        std::mem::take(&mut self.shared.lock().unwrap().overflow)
    }

    pub fn progress(&self) -> Vec<Progress> {
        self.shared.lock().unwrap().progress.clone()
    }

    /// Invalid saved intent prevents explicit jobs, not automatic acquisition.
    pub fn recovery_error(&self) -> Option<io::ErrorKind> {
        self.shared.lock().unwrap().recovery_error
    }

    pub fn error(&self) -> Option<io::ErrorKind> {
        self.shared.lock().unwrap().error
    }

    pub fn download(&self, scope: Scope) -> io::Result<Reply> {
        self.command(Command::Download(scope))
    }
    pub fn pause(&self, id: JobId) -> io::Result<Reply> {
        self.command(Command::Pause(id, true))
    }
    pub fn resume(&self, id: JobId) -> io::Result<Reply> {
        self.command(Command::Pause(id, false))
    }
    pub fn cancel(&self, id: JobId) -> io::Result<Reply> {
        self.command(Command::Cancel(id))
    }

    fn command(&self, command: Command) -> io::Result<Reply> {
        if self.mode == Mode::Scoped {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (send, reply) = mpsc::channel();
        self.send
            .try_send(Event::Command(command, send))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => io::ErrorKind::WouldBlock,
                mpsc::TrySendError::Disconnected(_) => io::ErrorKind::BrokenPipe,
            })?;
        Ok(reply)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if self.coordinator.is_some() {
            self.stop();
        }
    }
}
