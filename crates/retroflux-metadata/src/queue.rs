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
    // Local text is visible, but its portable revision isn't acknowledged.
    Publishing(Option<String>),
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
        matches!(
            self.stage,
            Stage::Identifying | Stage::Publishing(_) | Stage::Fetching
        )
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

    /// Reserve space per scope so a stalled or paused job cannot consume
    /// another job's window. Art (including retries) only counts toward the
    /// total bound, not the text refill threshold.
    /// Wait for a full batch of space to avoid a text request per image completion.
    pub fn can_feed(&self, id: JobId) -> bool {
        const LIMIT: usize = 4 * BATCH;
        let mut total = 0;
        let mut text = 0;
        for work in self.items.values().filter(|w| w.jobs.contains(&id)) {
            total += 1;
            if matches!(work.stage, Stage::Check | Stage::Identifying) {
                text += 1;
                if text == BATCH {
                    return false;
                }
            }
        }
        total + BATCH <= LIMIT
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

    pub fn foreground_publication(&self) -> bool {
        self.items
            .values()
            .any(|work| work.foreground.is_some() && matches!(work.stage, Stage::Publishing(_)))
    }

    pub fn published(&mut self) {
        let mut finished = Vec::new();
        for (path, work) in &mut self.items {
            if let Stage::Publishing(remote) = &mut work.stage {
                if let Some(remote) = remote.take() {
                    work.stage = Stage::Image(remote);
                    work.retry = None;
                } else {
                    finished.push(path.clone());
                }
            }
        }
        for path in finished {
            self.finish(&path, Outcome::Downloaded);
        }
        self.prune();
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

    fn priority(&self, work: &Work, now: Instant) -> Option<(usize, u64)> {
        let rank = work
            .foreground
            .filter(|_| self.settle.is_none_or(|at| at <= now))
            .or_else(|| {
                work.jobs
                    .iter()
                    .filter(|id| !self.paused.contains(id))
                    .map(|id| MAX_VIEW + usize::from(*id == BACKGROUND))
                    .min()
            })?;
        Some((rank, work.sequence))
    }

    pub fn foreground(&self, path: &Path, now: Instant) -> Option<usize> {
        self.items
            .get(path)?
            .foreground
            .filter(|_| self.settle.is_none_or(|at| at <= now))
    }

    /// Recheck consumers after preflight, independently of dispatch and retry state.
    pub fn authorized(&self, path: &Path, now: Instant) -> bool {
        self.items
            .get(path)
            .is_some_and(|work| self.priority(work, now).is_some())
    }

    pub fn recheck(&self, paths: &mut Vec<PathBuf>, now: Instant) {
        // A viewport can settle while the writer is checking disk. Leave
        // lower-priority work queued instead of making it part of the same
        // storage transaction or occupying the only identification lane.
        if self.settle.is_some_and(|due| due <= now) {
            let ready = self.ready(false, now);
            paths.retain(|path| ready.contains(path));
        } else {
            paths.retain(|path| self.authorized(path, now));
        }
    }

    pub fn ready(&self, images: bool, now: Instant) -> Vec<PathBuf> {
        let mut candidates: Vec<_> = self
            .items
            .values()
            .filter_map(|work| {
                if work.dispatched()
                    || matches!(work.stage, Stage::Image(_)) != images
                    || work.retry.is_some_and(|at| at > now)
                {
                    return None;
                }
                Some((self.priority(work, now)?, &work.game))
            })
            .collect();
        candidates.sort_unstable_by_key(|(priority, _)| *priority);
        let Some(((rank, _), first)) = candidates.first() else {
            return vec![];
        };
        let system = &first.system.id;
        candidates
            .iter()
            // A text batch is one transaction. Don't delay the selected
            // game's image behind a batch of unrelated durable receipts.
            .filter(|((priority, _), game)| {
                images || (&game.system.id == system && (*rank >= MAX_VIEW || *priority < MAX_VIEW))
            })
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
            .filter(|w| !w.dispatched())
            .filter_map(|w| {
                if self.priority(w, now).is_some() {
                    w.retry
                } else {
                    // Only settling foreground interest can become active on a timer.
                    w.foreground?;
                    self.settle.max(w.retry)
                }
            })
            .filter(|at| *at > now)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::System;
    use std::time::Duration;

    fn game(name: &str) -> Game {
        Game::new(name.into(), System::new("gb".into(), "data".into()).into())
    }

    #[test]
    fn authorization_rechecks_consumers_not_stage_or_retry() {
        let mut queue = Queue::default();
        let now = Instant::now();
        let settled = now + Duration::from_secs(1);
        let path = Path::new("a");
        queue.viewport(vec![game("a")], settled);
        queue.discover(1, game("a"));
        queue.failure(path, settled, Stage::Check);
        assert!(queue.authorized(path, now));
        queue.items.get_mut(path).unwrap().stage = Stage::Identifying;
        assert!(queue.authorized(path, now));
        queue.paused.insert(1);
        assert!(!queue.authorized(path, now));
        assert!(queue.authorized(path, settled));
        queue.viewport(vec![], settled);
        assert!(!queue.authorized(path, settled));
        assert!(!queue.authorized(Path::new("b"), settled));
    }

    #[test]
    fn a_collection_viewport_identifies_each_system_separately() {
        let mut queue = Queue::default();
        let now = Instant::now();
        let nes = Game::new(
            "nes/B.nes".into(),
            System::new("nes".into(), "data".into()).into(),
        );
        queue.viewport(vec![game("a"), nes.clone(), game("c")], now);
        assert_eq!(queue.ready(false, now), [game("a").path, game("c").path]);
        queue.finish(Path::new("a"), Outcome::Present);
        queue.finish(Path::new("c"), Outcome::Present);
        assert_eq!(queue.ready(false, now), [nes.path]);
    }

    #[test]
    fn publishing_work_survives_a_change_of_consumers_until_acknowledgement() {
        let now = Instant::now();
        let mut queue = Queue::default();
        for path in ["kept", "gone"] {
            queue.discover(1, game(path));
            queue.items.get_mut(Path::new(path)).unwrap().stage =
                Stage::Publishing(Some("art".into()));
        }
        queue.cancel(1);
        queue.discover(2, game("kept"));
        assert!(queue.ready(false, now).is_empty());
        queue.published();
        assert_eq!(queue.ready(true, now), [game("kept").path]);
        assert_eq!(queue.items.len(), 1);
    }

    #[test]
    fn only_published_images_can_dispatch_or_finish_a_job() {
        let mut queue = Queue::default();
        let now = Instant::now();
        for (path, remote) in [("text", None), ("image", Some("art".into()))] {
            queue.discover(1, game(path));
            queue.items.get_mut(Path::new(path)).unwrap().stage = Stage::Publishing(remote);
        }
        queue.discover(1, game("next"));
        assert_eq!(queue.ready(false, now), [game("next").path]);
        assert!(queue.ready(true, now).is_empty());
        assert!(queue.outcomes.is_empty());
        queue.published();
        assert_eq!(queue.ready(true, now), [game("image").path]);
        assert_eq!(queue.outcomes, [(1, Outcome::Downloaded)]);
    }

    #[test]
    fn foreground_commit_does_not_wait_for_unrelated_bulk_receipts() {
        let mut queue = Queue::default();
        let now = Instant::now();
        queue.discover(1, game("bulk"));
        queue.viewport(vec![game("selected"), game("nearby")], now);
        assert_eq!(
            queue.ready(false, now),
            [game("selected").path, game("nearby").path]
        );
        queue.image(Path::new("selected"), "art".into());
        queue.image(Path::new("nearby"), "art".into());
        assert_eq!(queue.ready(false, now), [game("bulk").path]);
    }

    #[test]
    fn selection_settled_during_preflight_does_not_wait_for_a_bulk_commit() {
        let mut queue = Queue::default();
        let now = Instant::now();
        queue.discover(1, game("bulk"));
        let mut batch = queue.ready(false, now);
        let settled = now + Duration::from_millis(300);
        queue.viewport(vec![game("selected")], settled);
        queue.recheck(&mut batch, now);
        assert_eq!(batch, [game("bulk").path]);
        queue.recheck(&mut batch, settled);
        assert!(batch.is_empty());
        assert_eq!(queue.ready(false, settled), [game("selected").path]);
        queue.finish(Path::new("selected"), Outcome::Present);
        assert_eq!(queue.ready(false, settled), [game("bulk").path]);
    }

    #[test]
    fn settling_only_delays_foreground_interest() {
        let mut queue = Queue::default();
        let now = Instant::now();
        let settled = now + Duration::from_millis(300);
        queue.discover(BACKGROUND, game("a"));
        queue.discover(1, game("b"));
        queue.discover(2, game("c"));
        queue.paused.insert(2);
        queue.viewport(vec![game("a"), game("c"), game("b")], settled);
        assert_eq!(queue.ready(false, now), [game("b").path, game("a").path]);
        assert_eq!(queue.wake(now), Some(settled));
        assert_eq!(
            queue.ready(false, settled),
            [game("a").path, game("c").path, game("b").path]
        );
        let retry = now + Duration::from_millis(100);
        queue.failure(Path::new("a"), retry, Stage::Image("art".into()));
        assert_eq!(queue.wake(now), Some(retry));
        assert_eq!(queue.ready(true, retry), [game("a").path]);
    }
}
