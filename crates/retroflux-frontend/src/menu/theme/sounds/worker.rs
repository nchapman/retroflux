use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::{EVENTS, device, wav};

#[cfg(feature = "playback")]
use crate::playback::AUDIO_DEVICE;
#[cfg(not(feature = "playback"))]
static AUDIO_DEVICE: RwLock<()> = RwLock::new(());

pub(super) struct Worker {
    tx: mpsc::SyncSender<Arc<Path>>,
    stopped: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

impl Worker {
    pub(super) fn start() -> Option<Self> {
        Self::spawn(|rx, stopped| {
            run(
                rx,
                || device::open(&stopped),
                Duration::from_secs(1),
                &stopped,
                &AUDIO_DEVICE,
            )
        })
    }

    pub(super) fn spawn(
        work: impl FnOnce(mpsc::Receiver<Arc<Path>>, Arc<AtomicBool>) + Send + 'static,
    ) -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(EVENTS.len());
        let stopped = Arc::new(AtomicBool::new(false));
        let cancel = stopped.clone();
        let thread = thread::Builder::new()
            .name("theme-sounds".into())
            .spawn(move || work(rx, cancel))
            .ok()?;
        Some(Self {
            tx,
            stopped,
            thread,
        })
    }

    pub(super) fn play(&self, path: Arc<Path>) {
        let _ = self.tx.try_send(path);
    }

    pub(super) fn stop(self) -> thread::JoinHandle<()> {
        // Dropping tx wakes an idle worker. Never join on the UI thread:
        // filesystem and device calls can block even after disconnect.
        self.stopped.store(true, Ordering::Release);
        self.thread
    }
}

pub(super) trait Sink {
    fn restart(&mut self, clip: Arc<wav::Clip>);
}

pub(super) fn run<S: Sink>(
    rx: mpsc::Receiver<Arc<Path>>,
    mut open: impl FnMut() -> Option<S>,
    idle: Duration,
    stopped: &AtomicBool,
    device: &RwLock<()>,
) {
    let mut cache = VecDeque::new();
    let mut sink = None;
    let mut deadline = Instant::now();
    loop {
        let mut path = if sink.is_some() {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(path) => path,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    sink = None;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            let Ok(path) = rx.recv() else { return };
            path
        };
        // Coalesce repeats received while reading a file or opening a device.
        loop {
            match rx.try_recv() {
                Ok(newer) => path = newer,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        // Cache failed reads too; rotating through systems cannot grow this list.
        let index = cache.iter().position(|(key, _)| *key == path);
        let entry = if let Some(i) = index {
            cache.remove(i).unwrap()
        } else {
            if cache.len() == EVENTS.len() {
                cache.pop_front();
            }
            let clip = wav::load(&path).map(Arc::new);
            (path, clip)
        };
        let clip = entry.1.clone();
        cache.push_back(entry);
        let Some(clip) = clip else { continue };
        if sink.is_none() {
            // A held direction shouldn't continuously probe an unavailable device.
            if Instant::now() < deadline {
                continue;
            }
            // Check cancellation under the lease so a late read cannot
            // race the game. Drop the stream before releasing the lease.
            let Ok(guard) = device.try_write() else {
                continue;
            };
            if stopped.load(Ordering::Acquire) {
                return;
            }
            let Some(output) = open() else {
                deadline = Instant::now() + idle;
                continue;
            };
            sink = Some((output, guard));
        }
        if stopped.load(Ordering::Acquire) {
            return;
        }
        if let Some((output, _)) = &mut sink {
            deadline = Instant::now() + clip.duration() + idle;
            output.restart(clip);
        }
    }
}
