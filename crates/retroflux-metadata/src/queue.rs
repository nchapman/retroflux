//! Pure scheduling state. The queue owns work; viewports and scans own interest.
use super::{Game, Instant, JobId, PathBuf};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

pub const MAX_VIEW: usize = 256;
pub const BATCH: usize = 16;
pub const BACKGROUND: JobId = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Present,
    Downloaded,
    Unmatched,
    Failed,
}

#[derive(Debug)]
pub enum Stage {
    Check,
    Identifying,
    Image(String),
    Fetching,
}

pub struct Work {
    pub game: Game,
    pub stage: Stage,
    foreground: Option<usize>,
    jobs: Vec<JobId>,
    sequence: u64,
    pub retry: Option<Instant>,
}

impl Work {
    fn dispatched(&self) -> bool {
        matches!(self.stage, Stage::Identifying | Stage::Fetching)
    }

    pub fn wanted(&self) -> bool {
        self.foreground.is_some() || !self.jobs.is_empty()
    }
}

#[derive(Default)]
pub struct Queue {
    pub items: HashMap<PathBuf, Work>,
    pub paused: HashSet<JobId>,
    sequence: u64,
    settle: Option<Instant>,
    recent: VecDeque<(blake3::Hash, Outcome)>,
    pub outcomes: Vec<(JobId, Outcome)>,
}

fn key(path: &Path) -> blake3::Hash {
    blake3::hash(path.as_os_str().as_encoded_bytes())
}

impl Queue {
    fn insert(&mut self, game: Game) -> &mut Work {
        self.sequence += 1;
        self.items.entry(game.path.clone()).or_insert(Work {
            game,
            stage: Stage::Check,
            foreground: None,
            jobs: vec![],
            sequence: self.sequence,
            retry: None,
        })
    }

    pub fn viewport(&mut self, games: Vec<Game>, due: Instant) {
        for work in self.items.values_mut() {
            work.foreground = None;
        }
        for (rank, game) in games.into_iter().take(MAX_VIEW).enumerate() {
            if self.recent(&game.path).is_none() {
                self.insert(game).foreground.get_or_insert(rank);
            }
        }
        self.prune();
        self.settle = Some(due);
    }

    fn recent(&self, path: &Path) -> Option<Outcome> {
        let hash = key(path);
        self.recent
            .iter()
            .find(|(h, _)| *h == hash)
            .map(|(_, outcome)| *outcome)
    }

    pub fn discover(&mut self, id: JobId, game: Game) {
        if let Some(result) = self.recent(&game.path) {
            self.outcomes.push((id, result));
        } else {
            let jobs = &mut self.insert(game).jobs;
            if !jobs.contains(&id) {
                jobs.push(id);
            }
        }
    }

    pub fn outstanding(&self, id: JobId) -> usize {
        self.items.values().filter(|w| w.jobs.contains(&id)).count()
    }

    pub fn cancel(&mut self, id: JobId) {
        self.paused.remove(&id);
        for work in self.items.values_mut() {
            work.jobs.retain(|&job| job != id);
        }
        self.prune();
    }

    fn prune(&mut self) {
        self.items.retain(|_, w| w.wanted() || w.dispatched());
    }

    pub fn finish(&mut self, path: &Path, outcome: Outcome) {
        let work = self.items.remove(path).expect("tracked result");
        self.outcomes
            .extend(work.jobs.iter().map(|id| (*id, outcome)));
        // A skipped game may just be temporarily absent on removable storage.
        if matches!(outcome, Outcome::Downloaded | Outcome::Unmatched) && work.wanted() {
            let cached = if outcome == Outcome::Downloaded {
                Outcome::Present
            } else {
                outcome
            };
            self.recent.push_front((key(path), cached));
            self.recent.truncate(512);
        }
    }

    pub fn image(&mut self, path: &Path, remote: String) {
        let work = self.items.get_mut(path).unwrap();
        work.stage = Stage::Image(remote);
        work.retry = None;
    }

    pub fn failure(&mut self, path: &Path, next: Instant, stage: Stage) {
        let work = self.items.get_mut(path).unwrap();
        if work.retry.is_some() || !work.wanted() {
            self.finish(path, Outcome::Failed);
        } else {
            work.stage = stage;
            work.retry = Some(next);
        }
    }

    fn priority(&self, work: &Work) -> Option<(usize, u64)> {
        let rank = work.foreground.or_else(|| {
            work.jobs
                .iter()
                .filter(|id| !self.paused.contains(id))
                .map(|id| MAX_VIEW + usize::from(*id == BACKGROUND))
                .min()
        })?;
        Some((rank, work.sequence))
    }

    fn due(&self, work: &Work) -> Option<Instant> {
        work.retry.max(work.foreground.and(self.settle))
    }

    pub fn ready(&self, images: bool, now: Instant) -> Vec<PathBuf> {
        let mut candidates: Vec<_> = self
            .items
            .values()
            .filter_map(|work| {
                if work.dispatched()
                    || matches!(work.stage, Stage::Image(_)) != images
                    || self.due(work).is_some_and(|at| at > now)
                {
                    return None;
                }
                Some((self.priority(work)?, &work.game))
            })
            .collect();
        candidates.sort_unstable_by_key(|(priority, _)| *priority);
        let Some((_, first)) = candidates.first() else {
            return vec![];
        };
        let system = &first.system.id;
        candidates
            .iter()
            .filter(|(_, game)| images || &game.system.id == system)
            .take(BATCH)
            .map(|(_, game)| game.path.clone())
            .collect()
    }

    pub fn pending(&self, now: Instant) -> bool {
        self.items
            .values()
            .any(|w| w.foreground.is_some() && w.retry.is_none_or(|at| at <= now))
    }

    pub fn wake(&self, now: Instant) -> Option<Instant> {
        self.items
            .values()
            .filter(|w| !w.dispatched() && self.priority(w).is_some())
            .filter_map(|w| self.due(w))
            .filter(|at| *at > now)
            .min()
    }
}
