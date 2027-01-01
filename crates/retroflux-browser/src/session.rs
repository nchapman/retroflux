//! Interactive session boundaries. The catalog used to queue a root request
//! is only a path descriptor until the opener returns. No writer may use it.
use super::*;
use std::time::Instant;

#[cfg(test)]
mod tests;

const SHUTDOWN_BUDGET: Duration = Duration::from_secs(2);

pub(super) struct Closing {
    finished: Receiver<io::Result<()>>,
    started: std::time::Instant,
}

#[cfg(feature = "sqlite-catalog")]
pub(super) enum Managed {
    Queued,
    Opening(Receiver<io::Result<Option<Catalog>>>),
    Ready(summary::SurveySource, Receiver<()>),
    ReadOnly,
    Failed,
}

impl Browser {
    /// Queue a private working catalog. Opening and recovery run on a worker;
    /// the first root page never waits for a full inventory scan. At handoff
    /// call [`Self::shutdown`] off the UI thread to export accepted changes.
    #[cfg(feature = "sqlite-catalog")]
    pub fn managed(
        root: PathBuf,
        local_base: PathBuf,
        extensions: &[&str],
        options: ListingOptions,
    ) -> Self {
        let mut browser = Self::new(root, local_base, extensions, options);
        browser.managed = Some(Managed::Queued);
        browser
    }

    /// Serialize library switches, including reopening the same physical
    /// library. The new browser remains navigable as a loading page.
    pub fn follow(&mut self, previous: Self) {
        self.closing = Some(previous.begin_shutdown());
    }

    pub(super) fn opening_catalog(&self) -> bool {
        #[cfg(feature = "sqlite-catalog")]
        if matches!(
            self.managed,
            Some(Managed::Queued | Managed::Opening(_) | Managed::Failed)
        ) {
            return true;
        }
        self.closing.is_some()
    }

    pub(super) fn manages_catalog(&self) -> bool {
        #[cfg(feature = "sqlite-catalog")]
        if matches!(self.managed, Some(Managed::Ready(..))) {
            return true;
        }
        false
    }

    pub(super) fn session_notice(&self) -> Option<Notice> {
        #[cfg(feature = "sqlite-catalog")]
        if matches!(self.managed, Some(Managed::ReadOnly)) {
            return Some(Notice::ReadOnly);
        }
        None
    }

    pub(super) fn writable(&self) -> bool {
        !self.opening_catalog() && self.session_notice().is_none()
    }

    pub(super) fn retry_session(&mut self) {
        #[cfg(feature = "sqlite-catalog")]
        if matches!(self.managed, Some(Managed::Failed | Managed::ReadOnly)) {
            self.managed = Some(Managed::Queued);
        }
    }

    pub(super) fn poll_session(&mut self) -> bool {
        if let Some(previous) = &self.closing {
            if matches!(self.page.listing, Listing::Failed(_)) {
                return false; // Retry keeps the same handoff barrier.
            }
            match previous.finished.try_recv() {
                Err(TryRecvError::Empty) if previous.started.elapsed() >= SHUTDOWN_BUDGET => {
                    self.notice = Some(Notice::Publication);
                    self.failed(io::ErrorKind::TimedOut);
                    return true;
                }
                Err(TryRecvError::Empty) => return false,
                Ok(Ok(())) => (),
                _ => self.notice = Some(Notice::Publication),
            }
            self.closing = None;
        }
        #[cfg(feature = "sqlite-catalog")]
        {
            let result = match &self.managed {
                Some(Managed::Queued) => {
                    let (send, receive) = mpsc::channel();
                    let catalog = self.catalog.clone();
                    let base = self.base.clone();
                    match thread::Builder::new()
                        .name("retroflux-open".into())
                        .spawn(move || {
                            let _ = send.send(open(catalog, base));
                        }) {
                        Ok(_) => {
                            self.managed = Some(Managed::Opening(receive));
                            return false;
                        }
                        Err(error) => Err(error),
                    }
                }
                Some(Managed::Opening(receive)) => match receive.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return false,
                    Err(TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
                },
                _ => return false,
            };
            let result = result.and_then(|catalog| {
                if let Some(catalog) = catalog {
                    self.catalog = catalog;
                    self.enable_managed_index()?;
                    let (source, drained) = summary::SurveySource::new(self.catalog.clone());
                    self.managed = Some(Managed::Ready(source, drained));
                } else {
                    self.managed = Some(Managed::ReadOnly);
                }
                Ok(())
            });
            if let Err(error) = result {
                self.managed = Some(Managed::Failed);
                self.failed(error.kind());
                return true;
            }
        }
        false
    }

    /// Drain accepted edits and publish after the event loop. A timeout
    /// is not a successful handoff: the worker keeps its lock until done.
    pub fn shutdown(self) -> io::Result<()> {
        self.begin_shutdown()
            .finished
            .recv_timeout(SHUTDOWN_BUDGET)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
            })?
    }

    // One deadline covers opening, reads, writes, joins and SQLite close.
    // A blocked filesystem call may outlive us; its worker retains the lock.
    fn begin_shutdown(self) -> Closing {
        let (send, finished) = mpsc::channel();
        let started = std::time::Instant::now();
        thread::spawn(move || {
            // Reserve a little of the outer budget to release handles and
            // report which worker missed its deadline.
            let deadline = started + SHUTDOWN_BUDGET - Duration::from_millis(50);
            let _ = send.send(self.drain(deadline));
        });
        Closing { finished, started }
    }

    fn drain(mut self, deadline: Instant) -> io::Result<()> {
        if let Some(previous) = self.closing.take() {
            return wait(&previous.finished, deadline, "previous library shutdown")?;
        }
        #[cfg(feature = "sqlite-catalog")]
        if let Some(Managed::Opening(receive)) = &self.managed {
            return wait(receive, deadline, "catalog open")?.map(drop);
        }

        self.flush_navigation();
        #[cfg(feature = "sqlite-catalog")]
        if let Some(Managed::Ready(source, _)) = &self.managed {
            source.revoke();
        }
        // Stop both producers before waiting on either. Readers cannot
        // append activity; don't let a stalled listing strand a committed edit.
        let metadata = std::mem::take(&mut self.metadata).begin_shutdown();
        let mut result = self
            .saves
            .take()
            .map_or(Ok(()), |saves| saves.shutdown_until(deadline));
        if let Some(metadata) = metadata {
            result = result.and(wait(&metadata, deadline, "metadata shutdown").and_then(|r| r));
        }
        #[cfg(feature = "sqlite-catalog")]
        if self.manages_catalog() {
            result = result.and(if Instant::now() < deadline {
                self.catalog.flush_working()
            } else {
                Err(io::Error::new(io::ErrorKind::TimedOut, "final publication"))
            });
        }
        drop(self.catalog);
        if let Some(history) = self.history.take() {
            result = result.and(history.shutdown_until(deadline));
        }
        #[cfg(feature = "sqlite-catalog")]
        {
            if let Some(index) = self.indexed.take() {
                result = result.and(index.shutdown(deadline));
            }
            if let Some(Managed::Ready(_, drained)) = &self.managed
                && let Err(mpsc::RecvTimeoutError::Timeout) =
                    drained.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                result = result.and(Err(io::Error::new(io::ErrorKind::TimedOut, "theme survey")));
            }
        }
        if let Some(read) = self.pending.take() {
            result = result.and(wait(&read, deadline, "library listing").map(drop));
        }
        result
    }
}

pub(super) fn wait<T>(
    receiver: &Receiver<T>,
    deadline: Instant,
    stage: &'static str,
) -> io::Result<T> {
    receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| {
            let kind = match error {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
            };
            io::Error::new(kind, stage)
        })
}

#[cfg(feature = "sqlite-catalog")]
fn open(paths: Catalog, base: PathBuf) -> io::Result<Option<Catalog>> {
    let root = paths.root();
    let data = paths.data_dir();
    if !root.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    // A browser with no usable private directory must never switch to a
    // second XML writer. Existing journals and binding failures fail closed.
    let Ok(local) = history::LocalDir::new(root, &base, data) else {
        return Ok(None);
    };
    let Some(state) = local.catalog_dir(root, data)? else {
        return Ok(None);
    };
    let catalog = Catalog::open_working(
        root.to_owned(),
        ListingOptions {
            data_dir: Some(data.to_owned()),
        },
        &state,
    )?;
    if catalog.publication_pending()? {
        catalog.flush_working()?;
    }
    Ok(Some(catalog))
}
