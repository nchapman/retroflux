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
    restored: bool,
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
            restored: false,
            background: false,
        }
    }

    pub fn enable(&mut self, mode: Mode, queue: &mut Queue) -> io::Result<()> {
        if mode != Mode::Scoped && !self.restored {
            for intent in store::load(self.directory)? {
                self.start(intent, queue);
            }
            self.restored = true;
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
        if !self.restored {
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

    /// At most two batches of speculative work per running scope. Never
    /// materialize another system merely to estimate the remaining count.
    pub fn feed(&mut self, queue: &mut Queue) -> bool {
        let Some(job) = self
            .active
            .iter_mut()
            .filter(|j| j.progress.status == Status::Running && !j.exhausted)
            .filter(|j| queue.outstanding(j.progress.id) < BATCH)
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
