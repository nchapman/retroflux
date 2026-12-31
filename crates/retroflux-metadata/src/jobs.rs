//! Durable user intent, separate from the replaceable viewport and one-shot sweep.
use super::queue::{BACKGROUND, BATCH, Outcome, Queue};
use super::store::{self, Intent, MAX_JOBS};
use super::{Catalog, Command, Game, JobId, Mode, Progress, Scope, Status, io};
use std::collections::VecDeque;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

struct Job<'a> {
    progress: Progress,
    cursor: Box<dyn Iterator<Item = io::Result<Game>> + 'a>,
    exhausted: bool,
}

pub struct Jobs<'a> {
    catalog: &'a Catalog,
    extensions: &'a [&'a str],
    directory: &'a Path,
    active: Vec<Job<'a>>,
    history: VecDeque<Progress>,
    restore_attempted: bool,
    recovery_error: Option<io::ErrorKind>,
    background: bool,
}

impl<'a> Jobs<'a> {
    pub fn new(catalog: &'a Catalog, extensions: &'a [&'a str], directory: &'a Path) -> Self {
        Self {
            catalog,
            extensions,
            directory,
            active: vec![],
            history: VecDeque::new(),
            restore_attempted: false,
            recovery_error: None,
            background: false,
        }
    }

    pub fn enable(&mut self, mode: Mode, queue: &mut Queue) -> io::Result<()> {
        if mode != Mode::Scoped && !self.restore_attempted {
            match store::load(self.directory) {
                Ok(intents) => {
                    for intent in intents {
                        self.start(intent, queue);
                    }
                }
                // serde_json reports truncated input separately from malformed data.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    self.recovery_error = Some(e.kind());
                }
                Err(e) => return Err(e),
            }
            self.restore_attempted = true;
        }
        if mode == Mode::Library && !self.background {
            self.start(
                Intent {
                    id: BACKGROUND,
                    scope: Scope::Library,
                    paused: false,
                },
                queue,
            );
            self.background = true;
        }
        Ok(())
    }

    pub fn recovery_error(&self) -> Option<io::ErrorKind> {
        self.recovery_error
    }

    fn start(&mut self, intent: Intent, queue: &mut Queue) {
        let Intent { id, scope, paused } = intent;
        let selector = match &scope {
            Scope::System(system) => Some(system.as_str()),
            Scope::Library => None,
        };
        let cursor = Box::new(self.catalog.metadata_games(self.extensions, selector));
        let status = if paused {
            queue.paused.insert(id);
            Status::Paused
        } else {
            Status::Running
        };
        let progress = Progress {
            id,
            scope,
            status,
            discovered: 0,
            present: 0,
            downloaded: 0,
            unmatched: 0,
            failed: 0,
            discovery_errors: 0,
        };
        self.active.push(Job {
            progress,
            cursor,
            exhausted: false,
        });
    }

    pub fn snapshot(&self) -> Vec<Progress> {
        self.active
            .iter()
            .map(|j| &j.progress)
            .chain(&self.history)
            .cloned()
            .collect()
    }

    fn intents(&self) -> Vec<Intent> {
        self.active
            .iter()
            .map(|j| &j.progress)
            .filter(|p| p.id != BACKGROUND)
            .map(|p| Intent {
                id: p.id,
                scope: p.scope.clone(),
                paused: p.status == Status::Paused,
            })
            .collect()
    }

    pub fn apply(&mut self, command: Command, queue: &mut Queue) -> io::Result<JobId> {
        if let Some(kind) = self.recovery_error() {
            return Err(kind.into());
        }
        if !self.restore_attempted {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut intents = self.intents();
        let id = match command {
            Command::Download(scope) => {
                if !store::valid_scope(&scope) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                if intents.len() >= MAX_JOBS {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let mut id = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64;
                while id == BACKGROUND
                    || intents.iter().any(|j| j.id == id)
                    || self.history.iter().any(|p| p.id == id)
                {
                    id = id.wrapping_add(1);
                }
                intents.push(Intent {
                    id,
                    scope,
                    paused: false,
                });
                store::save(self.directory, &intents)?;
                self.start(intents.pop().unwrap(), queue);
                id
            }
            Command::Pause(id, paused) => {
                intents
                    .iter_mut()
                    .find(|j| j.id == id)
                    .ok_or(io::ErrorKind::NotFound)?
                    .paused = paused;
                store::save(self.directory, &intents)?;
                let job = self
                    .active
                    .iter_mut()
                    .find(|j| j.progress.id == id)
                    .unwrap();
                job.progress.status = if paused {
                    queue.paused.insert(id);
                    Status::Paused
                } else {
                    queue.paused.remove(&id);
                    Status::Running
                };
                id
            }
            Command::Cancel(id) => {
                if !intents.iter().any(|j| j.id == id) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                intents.retain(|j| j.id != id);
                store::save(self.directory, &intents)?;
                queue.cancel(id);
                self.retire(id, Status::Cancelled);
                id
            }
        };
        Ok(id)
    }

    fn retire(&mut self, id: JobId, status: Status) {
        let index = self
            .active
            .iter()
            .position(|j| j.progress.id == id)
            .unwrap();
        let mut progress = self.active.remove(index).progress;
        progress.status = status;
        self.history.push_front(progress);
        self.history.truncate(MAX_JOBS);
    }

    /// Advance one running scope without materializing a count of remaining games.
    pub fn feed(&mut self, queue: &mut Queue) -> bool {
        let Some(job) = self
            .active
            .iter_mut()
            .filter(|j| j.progress.status == Status::Running && !j.exhausted)
            .filter(|j| queue.can_feed(j.progress.id))
            .min_by_key(|j| (j.progress.id == BACKGROUND, j.progress.discovered))
        else {
            return false;
        };
        let progress = &mut job.progress;
        for _ in 0..BATCH {
            match job.cursor.next() {
                Some(Ok(game)) => {
                    progress.discovered += 1;
                    queue.discover(progress.id, game);
                }
                Some(Err(_)) => progress.discovery_errors += 1,
                None => {
                    job.exhausted = true;
                    break;
                }
            }
        }
        true
    }

    pub fn collect(&mut self, queue: &mut Queue) -> io::Result<()> {
        for (id, outcome) in queue.outcomes.drain(..) {
            let Some(job) = self.active.iter_mut().find(|j| j.progress.id == id) else {
                continue;
            };
            let p = &mut job.progress;
            match outcome {
                Outcome::Present => p.present += 1,
                Outcome::Downloaded => p.downloaded += 1,
                Outcome::Unmatched => p.unmatched += 1,
                Outcome::Failed => p.failed += 1,
            }
        }
        while let Some(job) = self.active.iter().find(|j| {
            j.exhausted
                && j.progress.status == Status::Running
                && queue.outstanding(j.progress.id) == 0
        }) {
            let id = job.progress.id;
            if id != BACKGROUND {
                let mut intents = self.intents();
                intents.retain(|j| j.id != id);
                store::save(self.directory, &intents)?;
            }
            self.retire(id, Status::Finished);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Stage;
    use std::fs;
    use std::time::{Duration, Instant};

    #[test]
    fn image_retries_leave_room_for_several_text_batches_but_not_the_whole_library() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let root = dir.join("roms");
        fs::create_dir_all(root.join("gb")).unwrap();
        for i in 0..8 * BATCH {
            fs::write(root.join(format!("gb/{i}.gb")), []).unwrap();
        }
        let catalog = Catalog::new(root, Default::default());
        let mut jobs = Jobs::new(&catalog, &["gb"], &dir);
        let mut q = Queue::default();
        jobs.enable(Mode::Jobs, &mut q).unwrap();
        let id = jobs
            .apply(Command::Download(Scope::Library), &mut q)
            .unwrap();
        let now = Instant::now();
        for batch in 0..4 {
            assert!(jobs.feed(&mut q), "text batch {batch}");
            let paths = q.ready(false, now);
            assert_eq!(paths.len(), BATCH);
            for path in paths {
                q.image(&path, "art".into());
                if batch == 0 {
                    q.failure(
                        &path,
                        now + Duration::from_secs(60),
                        Stage::Image("art".into()),
                    );
                }
            }
        }
        assert!(!jobs.feed(&mut q));
        for path in q.ready(true, now) {
            q.finish(&path, Outcome::Downloaded);
        }
        jobs.apply(Command::Pause(id, true), &mut q).unwrap();
        assert!(!jobs.feed(&mut q));
        jobs.apply(Command::Pause(id, false), &mut q).unwrap();
        assert!(jobs.feed(&mut q));
        assert_eq!(q.outstanding(id), 4 * BATCH);
    }

    #[test]
    fn unavailable_state_propagates_and_can_be_retried() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap().join("state");
        let catalog = Catalog::new(home.path().join("roms"), Default::default());
        let mut jobs = Jobs::new(&catalog, &["gb"], &dir);
        let mut q = Queue::default();
        assert_eq!(
            jobs.enable(Mode::Library, &mut q).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(jobs.recovery_error(), None);
        assert!(jobs.snapshot().is_empty());
        fs::create_dir(&dir).unwrap();
        jobs.enable(Mode::Jobs, &mut q).unwrap();
        jobs.apply(Command::Download(Scope::Library), &mut q)
            .unwrap();
    }

    #[test]
    fn corrupt_intent_blocks_edits_without_blocking_an_automatic_pass() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let catalog = Catalog::new(dir.join("roms"), Default::default());
        let path = dir.join("jobs.json");
        for bytes in ["not json", "["] {
            fs::write(&path, bytes).unwrap();
            let mut jobs = Jobs::new(&catalog, &["gb"], &dir);
            let mut q = Queue::default();
            jobs.enable(Mode::Jobs, &mut q).unwrap();
            assert!(jobs.snapshot().is_empty());
            jobs.enable(Mode::Library, &mut q).unwrap();
            assert_eq!(jobs.snapshot()[0].id, BACKGROUND);
            let error = jobs
                .apply(Command::Download(Scope::Library), &mut q)
                .unwrap_err();
            assert_eq!(jobs.recovery_error(), Some(error.kind()));
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        }
    }
}
