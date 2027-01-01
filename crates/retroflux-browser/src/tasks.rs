//! One lazy executor per library session. Native callbacks only post a
//! notification; the frontend installs results on its next turn. As with
//! RetroArch 4e43908 menu/menu_driver.c:20364, no worker mutates UI state.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::runtime::{Builder, Handle};
use tokio::sync::oneshot;

struct Driver {
    handle: Handle,
    // Last owner disconnects the coordinator. Never join a stalled filesystem
    // operation from a Drop on the window thread.
    _stop: oneshot::Sender<()>,
}

impl Driver {
    fn start() -> io::Result<Self> {
        let runtime = Builder::new_current_thread()
            .thread_name("retroflux-io")
            .max_blocking_threads(4)
            .enable_time()
            .build()?;
        let handle = runtime.handle().clone();
        let (stop, stopped) = oneshot::channel();
        thread::Builder::new()
            .name("retroflux-tasks".into())
            .spawn(move || {
                let _ = runtime.block_on(stopped);
            })?;
        Ok(Self {
            handle,
            _stop: stop,
        })
    }
}

type Callback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    driver: OnceLock<Driver>,
    callback: Mutex<Option<Callback>>,
    posted: AtomicBool,
}

/// A coalesced notification for one set of completion queues. Producers
/// publish before posting. The owner rearms before inspecting the queues.
#[derive(Default, Clone)]
pub struct Wake(Arc<Shared>);

impl Wake {
    pub(super) fn handle(&self) -> io::Result<&Handle> {
        // Only the browser owner starts work. Producers just share the handle.
        if self.0.driver.get().is_none() {
            let _ = self.0.driver.set(Driver::start()?);
        }
        Ok(&self.0.driver.get().unwrap().handle)
    }

    pub(super) fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<Receiver<io::Result<T>>> {
        let (send, receive) = mpsc::channel();
        let wake = self.clone();
        self.handle()?.spawn(async move {
            let result = tokio::task::spawn_blocking(work)
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)));
            if send.send(result).is_ok() {
                wake.post();
            }
        });
        Ok(receive)
    }

    /// Install or replace the listener, replaying a pending notification.
    pub fn connect(&self, callback: Callback) {
        let previous = self.0.callback.lock().unwrap().replace(callback.clone());
        drop(previous);
        if self.0.posted.load(Ordering::Acquire) {
            callback();
        }
    }

    pub fn post(&self) {
        if !self.0.posted.swap(true, Ordering::AcqRel) {
            let callback = self.0.callback.lock().unwrap().clone();
            if let Some(wake) = callback {
                wake();
            }
        }
    }

    // Rearm before inspecting any queues. A publication during this turn
    // either gets consumed now or schedules another turn.
    pub fn rearm(&self) {
        self.0.posted.swap(false, Ordering::AcqRel);
    }

    pub fn disconnect(&self) {
        let previous = self.0.callback.lock().unwrap().take();
        drop(previous);
    }

    pub fn connected(&self) -> bool {
        self.0.callback.lock().unwrap().is_some()
    }
}

impl Browser {
    /// Supply a nonblocking host notification. Poll on the host thread, never
    /// from the callback. Replacing a callback also wakes the new listener.
    pub fn set_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake.connect(Arc::new(wake));
        self.wake.post();
    }

    /// Whether a periodic update is still needed in addition to the metadata
    /// and history deadlines. Poll-only embedders need no executor of their own.
    pub fn needs_tick(&self) -> bool {
        if !self.wake.connected() {
            return self.loading() || self.polling_history();
        }
        self.closing.is_some() && !matches!(self.page.listing, Listing::Failed(_))
            || matches!(self.page.listing, Listing::Queued)
                && !matches!(self.managed, Some(session::Managed::Opening(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_coalesce_until_the_next_turn() {
        let wake = Wake::default();
        let (tx, rx) = mpsc::channel();
        wake.connect(Arc::new(move || tx.send(()).unwrap()));
        for _ in 0..100 {
            wake.post();
        }
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        wake.rearm();
        wake.post();
        rx.try_recv().unwrap();
    }

    #[test]
    fn wake_follows_delivery_and_a_blocked_read_does_not_serialize_the_runtime() {
        let wake = Wake::default();
        let (tx, rx) = mpsc::channel();
        wake.connect(Arc::new(move || tx.send(()).unwrap()));
        let (resume, wait) = mpsc::channel();
        let blocked = wake.read(move || Ok(wait.recv().unwrap())).unwrap();
        let ready = wake.read(|| Ok(42)).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(ready.try_recv().unwrap().unwrap(), 42);
        assert!(blocked.try_recv().is_err());
        wake.rearm();
        resume.send(7).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(blocked.try_recv().unwrap().unwrap(), 7);
    }
}
