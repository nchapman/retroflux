//! One coordinator owns the scheduler, discovery cursors and publication. Only
//! HTTP and image decoding fan out. Neither the UI nor a library lock waits on HTTP.
use super::jobs::Jobs;
use super::queue::{Outcome, Queue, Stage};
use super::{
    Catalog, Change, Command, Duration, Game, Instant, JobId, Mailbox, Match, Mode, PathBuf,
    Provider, io, store,
};
use retroflux_library::{MetadataNeed, content_stem};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, SyncSender},
};
use std::thread;

pub struct Config {
    pub catalog: Catalog,
    pub base: PathBuf,
    pub root: PathBuf,
    pub extensions: Arc<[String]>,
    pub mode: Mode,
    pub settle: Duration,
    pub retry: Duration,
}

pub(super) enum Event {
    Wake,
    Command(Command, mpsc::Sender<io::Result<JobId>>),
    Prepared(Vec<PathBuf>, io::Result<()>),
    Identified(Vec<PathBuf>, io::Result<Vec<Option<Match>>>),
    Fetched(usize, PathBuf, String, io::Result<Vec<u8>>),
}

#[cfg(test)]
mod tests;

// Dispatch order doesn't determine completion order. Among results already
// waiting for disk, prefer the current viewport. Don't cross a control or wake,
// and never wait for another HTTP result to arrive.
fn next_event(events: &mut VecDeque<Event>, queue: &Queue, now: Instant) -> Event {
    let mut best = 0;
    let mut rank = super::queue::MAX_VIEW;
    for (index, event) in events.iter().enumerate() {
        let paths = match event {
            Event::Prepared(paths, _) | Event::Identified(paths, _) => paths.as_slice(),
            Event::Fetched(_, path, ..) => std::slice::from_ref(path),
            Event::Command(..) | Event::Wake => break,
        };
        for path in paths {
            if let Some(priority) = queue.foreground(path, now)
                && priority < rank
            {
                best = index;
                rank = priority;
            }
        }
    }
    events.remove(best).expect("at least one event")
}

fn worker<T: Send + 'static>(
    name: &str,
    events: SyncSender<Event>,
    mut run: impl FnMut(T) -> Event + Send + 'static,
) -> io::Result<SyncSender<T>> {
    let (send, jobs) = mpsc::sync_channel(1);
    thread::Builder::new().name(name.into()).spawn(move || {
        for job in jobs {
            if events.send(run(job)).is_err() {
                break;
            }
        }
    })?;
    Ok(send)
}

struct Lane<T> {
    send: SyncSender<T>,
    busy: bool,
}

impl<T> Lane<T> {
    fn start(&mut self, job: T) -> io::Result<()> {
        self.send
            .try_send(job)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.busy = true;
        Ok(())
    }
}

enum Request {
    Prepare(Vec<PathBuf>),
    Identify(String, Vec<PathBuf>),
}

struct Session<'a> {
    config: &'a Config,
    directory: &'a Path,
    shared: Arc<Mutex<Mailbox>>,
    jobs: Jobs<'a>,
    queue: Queue,
    prepared: bool,
    unflushed: usize,
    publish_by: Option<Instant>,
    text: Lane<Request>,
    images: Vec<Lane<(PathBuf, String)>>,
    offline: Option<Instant>,
}

pub(super) fn run(
    config: Config,
    shared: Arc<Mutex<Mailbox>>,
    send: SyncSender<Event>,
    receive: Receiver<Event>,
    mut provider: impl Provider,
) -> io::Result<()> {
    // Drop only signals shutdown. Serialize with the previous coordinator's
    // final publication/intent write, never with its detached HTTP requests.
    let _lease = loop {
        if shared.lock().unwrap().closed {
            return Ok(());
        }
        match config.catalog.metadata_lease() {
            Ok(lease) => break lease,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::park_timeout(Duration::from_millis(25));
            }
            Err(e) => return Err(e),
        }
    };
    let directory = store::directory(&config.root, &config.base, config.catalog.data_dir())?;
    let extensions: Vec<_> = config.extensions.iter().map(String::as_str).collect();
    let mut images = vec![];
    for slot in 0..3 {
        let client = provider.clone();
        let send = worker(
            "metadata-image",
            send.clone(),
            move |(path, remote): (PathBuf, String)| {
                let result = client.artwork(&remote);
                Event::Fetched(slot, path, remote, result)
            },
        )?;
        images.push(Lane { send, busy: false });
    }
    let send = worker("metadata-identify", send, move |request| {
        let (system, paths) = match request {
            Request::Prepare(paths) => return Event::Prepared(paths, provider.prepare()),
            Request::Identify(system, paths) => (system, paths),
        };
        let stems: Vec<_> = paths
            .iter()
            .map(|p| content_stem(p).and_then(|s| s.to_str()).unwrap_or_default())
            .collect();
        let result = provider.identify(&system, &stems);
        Event::Identified(paths, result)
    })?;
    let mut session = Session {
        config: &config,
        directory: &directory,
        shared,
        jobs: Jobs::new(&config.catalog, &extensions, &directory),
        queue: Queue::default(),
        prepared: false,
        unflushed: 0,
        publish_by: None,
        text: Lane { send, busy: false },
        images,
        offline: None,
    };
    // Reconcile interrupted text publications before resuming their images.
    config.catalog.checkpoint()?;
    session.jobs.enable(config.mode, &mut session.queue)?;
    session.drive(receive)?;
    config.catalog.checkpoint()
}

impl Session<'_> {
    fn checkpoint(&mut self) -> io::Result<()> {
        self.config.catalog.checkpoint()?;
        self.unflushed = 0;
        self.publish_by = None;
        self.queue.published();
        Ok(())
    }

    fn drive(&mut self, receive: Receiver<Event>) -> io::Result<()> {
        let mut events = VecDeque::from([Event::Wake]);
        loop {
            let (active, viewport, upgrade) = {
                let mut state = self.shared.lock().unwrap();
                if state.closed {
                    return Ok(());
                }
                (
                    state.active,
                    state.viewport.take(),
                    std::mem::take(&mut state.upgrade),
                )
            };
            if upgrade {
                self.jobs.enable(Mode::Library, &mut self.queue)?;
            }
            if let Some(games) = viewport {
                self.queue
                    .viewport(games, Instant::now() + self.config.settle);
            }
            // At most one result per busy worker. A buffered result still
            // owns its lane, so this doesn't grow the image memory budget.
            let now = Instant::now();
            if self.queue.pending(now) {
                let room = 1 + self.images.len() - events.len();
                events.extend(receive.try_iter().take(room));
            }
            match next_event(&mut events, &self.queue, now) {
                Event::Command(command, send) => {
                    let result = self.jobs.apply(command, &mut self.queue);
                    self.shared.lock().unwrap().progress = self.jobs.snapshot();
                    let _ = send.send(result);
                }
                Event::Prepared(paths, result) => {
                    match result {
                        Ok(()) => {
                            self.prepared = true;
                            self.text.busy = false;
                            // Recheck both current interest and local eligibility.
                            for path in paths {
                                let work = self.queue.items.get_mut(&path).unwrap();
                                if work.wanted() {
                                    work.stage = Stage::Check;
                                } else {
                                    self.queue.finish(&path, Outcome::Failed);
                                }
                            }
                        }
                        Err(e) => self.identified(paths, Err(e)),
                    }
                }
                Event::Identified(paths, result) => self.identified(paths, result),
                Event::Fetched(slot, path, remote, result) => {
                    self.fetched(slot, path, remote, result)
                }
                Event::Wake => (),
            }
            let now = Instant::now();
            self.offline = self.offline.filter(|at| *at > now);
            // Release selected artwork before assigning lanes to bulk work.
            if let Some(due) = self.publish_by
                && (!active
                    || now >= due
                    || self.unflushed >= 4 * super::queue::BATCH
                    || self.queue.foreground_publication())
            {
                self.checkpoint()?;
            }
            self.jobs.collect(&mut self.queue)?;
            // Give newly committed art the first free lane before starting
            // another potentially expensive text preflight.
            let mut again = active && self.dispatch_images()?;
            if active && self.offline.is_none() {
                again |= self.dispatch_text(now)? || self.jobs.feed(&mut self.queue);
            }
            // Drain a short tail at idle. While requests are in flight the
            // timer still wakes us even if the provider stalls.
            if self.publish_by.is_some()
                && !again
                && !self.text.busy
                && !self.images.iter().any(|lane| lane.busy)
            {
                self.checkpoint()?;
                again = true;
            }
            #[cfg(feature = "metadata-bench")]
            super::PEAK_QUEUED
                .fetch_max(self.queue.items.len(), std::sync::atomic::Ordering::Relaxed);
            // More immediately useful work? Give controls and completions a turn first.
            let deadline = self
                .queue
                .wake(now)
                .into_iter()
                .chain(self.offline)
                .chain(self.publish_by)
                .min();
            {
                let mut state = self.shared.lock().unwrap();
                if state.viewport.is_none() {
                    state.pending = self.queue.pending(now) && self.offline.is_none();
                    state.deadline = deadline;
                }
                state.initialized = true;
                state.recovery_error = self.jobs.recovery_error();
                state.progress = self.jobs.snapshot();
            }
            if !events.is_empty() {
                continue;
            }
            let event = if again {
                receive.try_recv().unwrap_or(Event::Wake)
            } else if let Some(due) = deadline.filter(|_| active) {
                receive
                    .recv_timeout(due.saturating_duration_since(Instant::now()))
                    .unwrap_or(Event::Wake)
            } else {
                receive.recv().map_err(|_| io::ErrorKind::BrokenPipe)?
            };
            events.push_back(event);
        }
    }

    fn changed(&self, path: &Path, descriptions: Option<Game>) {
        let mut state = self.shared.lock().unwrap();
        let notify = if state.changes.is_empty() {
            state.notify.clone()
        } else {
            None
        };
        let artwork = descriptions.is_none();
        if let Some(old) = state.changes.iter_mut().find(|g| g.path == path) {
            old.artwork |= artwork;
            if descriptions.is_some() {
                old.descriptions = descriptions;
            }
        } else if state.changes.len() < 512 {
            state.changes.push(Change {
                path: path.into(),
                descriptions,
                artwork,
            });
        } else {
            state.overflow = true;
        }
        drop(state);
        if let Some(wake) = notify {
            wake();
        }
    }

    fn dispatch_text(&mut self, now: Instant) -> io::Result<bool> {
        if self.text.busy {
            return Ok(false);
        }
        let paths = self.queue.ready(false, now);
        if paths.is_empty() {
            return Ok(false);
        }
        let games: Vec<_> = paths
            .iter()
            .map(|p| self.queue.items[p].game.clone())
            .collect();
        let mut eligible = vec![];
        let catalog = &self.config.catalog;
        let needs = catalog.metadata_needs(&games, self.directory);
        // Isolate a disappearing ROM instead of discarding its whole screen.
        let needs: Vec<_> = match needs {
            Ok(needs) => needs.into_iter().map(Some).collect(),
            Err(_) => games
                .iter()
                .map(|g| {
                    catalog
                        .metadata_needs(std::slice::from_ref(g), self.directory)
                        .ok()?
                        .pop()
                })
                .collect(),
        };
        for (path, need) in paths.into_iter().zip(needs) {
            match need {
                Some(MetadataNeed::Present) => self.queue.finish(&path, Outcome::Present),
                Some(MetadataNeed::Identify) => eligible.push(path),
                Some(MetadataNeed::Artwork(remote)) => self.queue.image(&path, remote),
                None => self.queue.finish(&path, Outcome::Failed),
            }
        }
        if !eligible.is_empty() {
            let mut state = self.shared.lock().unwrap();
            if state.closed || !state.active {
                return Ok(true);
            }
            let now = Instant::now();
            if let Some(games) = state.viewport.take() {
                self.queue.viewport(games, now + self.config.settle);
            }
            self.queue.recheck(&mut eligible, now);
            if eligible.is_empty() {
                return Ok(true);
            }
            for path in &eligible {
                self.queue.items.get_mut(path).unwrap().stage = Stage::Identifying;
            }
            self.text.start(if self.prepared {
                Request::Identify(games[0].system.id.clone(), eligible)
            } else {
                Request::Prepare(eligible)
            })?;
        }
        Ok(true)
    }

    fn identified(&mut self, paths: Vec<PathBuf>, result: io::Result<Vec<Option<Match>>>) {
        self.text.busy = false;
        let Some(results) = result.ok().filter(|r| r.len() == paths.len()) else {
            let retry = Instant::now() + self.config.retry;
            self.offline = Some(retry);
            for path in paths {
                self.queue.failure(&path, retry, Stage::Check);
            }
            return;
        };
        let mut updates = vec![];
        for (path, result) in paths.into_iter().zip(results) {
            let work = &self.queue.items[&path];
            if !work.wanted() {
                self.queue.finish(&path, Outcome::Failed);
            } else if let Some((data, remote)) = result {
                updates.push((work.game.clone(), data, remote));
            } else {
                self.queue.finish(&path, Outcome::Unmatched);
            }
        }
        if !updates.is_empty() {
            self.publish(&updates);
        }
    }

    fn publish(&mut self, updates: &[(Game, super::Enrichment, Option<String>)]) {
        let saved = match self
            .config
            .catalog
            .publish_metadata(updates, self.directory)
        {
            Ok(games) => games,
            Err(e)
                if updates.len() > 1
                    && matches!(
                        e.kind(),
                        io::ErrorKind::InvalidInput
                            | io::ErrorKind::InvalidData
                            | io::ErrorKind::NotFound
                    ) =>
            {
                let mid = updates.len() / 2;
                self.publish(&updates[..mid]);
                self.publish(&updates[mid..]);
                return;
            }
            Err(_) => {
                for (game, _, _) in updates {
                    self.queue.failure(
                        &game.path,
                        Instant::now() + self.config.retry,
                        Stage::Check,
                    );
                }
                return;
            }
        };
        let deferred = self.config.catalog.defers_publication();
        if deferred && !saved.is_empty() {
            self.unflushed += saved.len();
            self.publish_by
                .get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
        }
        for (game, _, remote) in updates {
            let path = &game.path;
            let Some(committed) = saved.iter().find(|g| &g.path == path) else {
                self.queue.finish(path, Outcome::Present);
                continue;
            };
            self.changed(path, Some(committed.clone()));
            if deferred {
                self.queue.items.get_mut(path).unwrap().stage = Stage::Publishing(remote.clone());
            } else if let Some(remote) = remote {
                self.queue.image(path, remote.clone());
            } else {
                self.queue.finish(path, Outcome::Downloaded);
            }
        }
    }

    fn dispatch_images(&mut self) -> io::Result<bool> {
        let mut state = self.shared.lock().unwrap();
        if state.closed || !state.active {
            return Ok(false);
        }
        let now = Instant::now();
        let changed = state.viewport.is_some();
        if let Some(games) = state.viewport.take() {
            self.queue.viewport(games, now + self.config.settle);
        }
        let paths = self.queue.ready(true, now);
        for (lane, path) in self.images.iter_mut().filter(|l| !l.busy).zip(paths) {
            let work = self.queue.items.get_mut(&path).unwrap();
            if work.retry.is_some() {
                // Backoff can outlive the fill that authorized this remote. Keep
                // the retry marker so another failure is terminal.
                drop(state);
                let needs = self
                    .config
                    .catalog
                    .metadata_needs(std::slice::from_ref(&work.game), self.directory);
                state = self.shared.lock().unwrap();
                if state.closed || !state.active || state.viewport.is_some() {
                    return Ok(true);
                }
                match (&work.stage, needs.as_deref()) {
                    (Stage::Image(remote), Ok([MetadataNeed::Artwork(current)]))
                        if current == remote => {}
                    (_, result) => {
                        let outcome = if result.is_ok() {
                            Outcome::Present
                        } else {
                            Outcome::Failed
                        };
                        self.queue.finish(&path, outcome);
                        return Ok(true);
                    }
                }
            }
            let Stage::Image(remote) = std::mem::replace(&mut work.stage, Stage::Fetching) else {
                unreachable!()
            };
            lane.start((path, remote))?;
        }
        Ok(changed)
    }

    fn fetched(&mut self, slot: usize, path: PathBuf, remote: String, result: io::Result<Vec<u8>>) {
        self.images[slot].busy = false;
        let work = &self.queue.items[&path];
        if !work.wanted() {
            self.queue.finish(&path, Outcome::Failed);
            return;
        }
        match result.and_then(|bytes| {
            self.config
                .catalog
                .publish_artwork(&work.game, &remote, &bytes, self.directory)
        }) {
            Ok(installed) => {
                if installed {
                    self.changed(&path, None);
                }
                self.queue.finish(&path, Outcome::Downloaded);
            }
            Err(_) => self.queue.failure(
                &path,
                Instant::now() + self.config.retry,
                Stage::Image(remote),
            ),
        }
    }
}
