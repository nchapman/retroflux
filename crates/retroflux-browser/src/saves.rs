//! One ordered writer per session. A game can start and finish before the
//! browser polls even once; neither update may depend on the UI running.
use super::*;
use retroflux_library::Committed;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) fn failure(action: Action) -> Notice {
    match action {
        Action::Favorite(_) => Notice::FavoritesSave,
        _ => Notice::RecentSave,
    }
}

pub(super) struct Completion {
    pub path: PathBuf,
    pub action: Action,
    pub result: io::Result<Committed>,
}

#[derive(Default)]
struct Publication {
    committed: u64,
    published: u64,
    failed: bool,
    changed: bool,
}

impl Publication {
    fn report(&mut self, failed: bool) {
        self.changed |= self.failed != failed;
        self.failed = failed;
    }
}

pub(super) struct Saves {
    send: Option<tokio::sync::mpsc::Sender<(Game, Action)>>,
    pending: VecDeque<(PathBuf, String, Action)>,
    results: Receiver<io::Result<Committed>>,
    workers: Vec<Receiver<()>>,
    publication: Arc<Mutex<Publication>>,
}

// Local commits run in order. Publication observes only the newest revision,
// with a fixed deadline so continuous edits cannot postpone a checkpoint.
// Closing the input interrupts the timer: the owner drains and flushes.
async fn publish(
    catalog: Catalog,
    mut changes: tokio::sync::watch::Receiver<u64>,
    status: Arc<Mutex<Publication>>,
    wake: Wake,
) {
    while changes.changed().await.is_ok() {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, changes.changed()).await {
                Ok(Ok(())) => (),
                Ok(Err(_)) => return,
                Err(_) => break,
            }
        }
        let through = *changes.borrow_and_update();
        let store = catalog.clone();
        let failed = !matches!(
            tokio::task::spawn_blocking(move || store.checkpoint()).await,
            Ok(Ok(()))
        );
        {
            let mut state = status.lock().unwrap();
            state.published = through;
            state.report(failed);
        }
        wake.post();
    }
}

impl Saves {
    pub fn new(catalog: Catalog, managed: bool, wake: Wake) -> io::Result<Self> {
        let mut workers = Vec::new();
        let publication = Arc::new(Mutex::new(Publication::default()));
        let runtime = wake.handle()?.clone();
        let notify = if managed && catalog.defers_publication() {
            let (notify, changes) = tokio::sync::watch::channel(0);
            let publisher = publish(catalog.clone(), changes, publication.clone(), wake.clone());
            let (done, finished) = mpsc::channel();
            runtime.spawn(async move {
                publisher.await;
                let _ = done.send(());
            });
            workers.push(finished);
            Some(notify)
        } else {
            None
        };
        let (send, mut jobs) = tokio::sync::mpsc::channel::<(Game, Action)>(8);
        let (done, results) = mpsc::channel();
        let status = publication.clone();
        let (stopped, finished) = mpsc::channel();
        runtime.spawn(async move {
            while let Some((game, action)) = jobs.recv().await {
                let store = catalog.clone();
                let result = tokio::task::spawn_blocking(move || store.commit(&game, action))
                    .await
                    .unwrap_or_else(|error| Err(io::Error::other(error)));
                if result.is_ok()
                    && let Some(notify) = &notify
                {
                    let mut state = status.lock().unwrap();
                    state.committed = state.committed.wrapping_add(1);
                    if notify.send(state.committed).is_err() {
                        state.published = state.committed;
                        state.report(true);
                    }
                }
                // Even after a timeout, finish every accepted edit.
                let _ = done.send(result);
                wake.post();
            }
            drop(notify);
            drop(catalog);
            let _ = stopped.send(());
        });
        workers.push(finished);
        Ok(Self {
            send: Some(send),
            pending: VecDeque::new(),
            results,
            workers,
            publication,
        })
    }

    pub fn publication_failed(&self) -> bool {
        self.publication.lock().unwrap().failed
    }

    pub fn needs_poll(&self) -> bool {
        let status = self.publication.lock().unwrap();
        self.busy() || status.committed != status.published || status.changed
    }

    pub fn take_publication_change(&mut self) -> bool {
        std::mem::take(&mut self.publication.lock().unwrap().changed)
    }

    #[cfg(test)]
    fn shutdown(self) -> io::Result<()> {
        self.shutdown_until(Instant::now() + Duration::from_secs(2))
    }

    pub fn shutdown_until(mut self, deadline: Instant) -> io::Result<()> {
        self.send.take();
        let mut result = Ok(());
        while let Some(worker) = self.workers.pop() {
            result = result.and(session::wait(&worker, deadline, "activity shutdown"));
        }
        if result.is_err() {
            self.pending.clear(); // Don't spend a second Drop budget.
            return result;
        }
        while let Some(done) = self.result() {
            result = result.and(done.result.map(|_| ()));
        }
        result
    }

    pub fn push(&mut self, game: Game, action: Action) -> io::Result<()> {
        // Bound both requests and unpolled results. Reserve room to record
        // the next launch and return even during a burst of favorite edits.
        let limit = match action {
            Action::Favorite(_) => 6,
            Action::Started(_) => 7,
            Action::Finished(..) => 8,
        };
        if self.pending.len() >= limit {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let key = (game.path.clone(), game.system.id.clone(), action);
        self.send
            .as_ref()
            .unwrap()
            .try_send((game, action))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.pending.push_back(key);
        Ok(())
    }

    pub fn favorite(&self, game_path: &Path) -> Option<bool> {
        self.pending
            .iter()
            .rev()
            .find_map(|(path, _, action)| match action {
                Action::Favorite(value) if path == game_path => Some(*value),
                _ => None,
            })
    }

    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn affects(&self, location: &Location) -> bool {
        match location {
            Location::Collections => false,
            Location::Folder(folder) => self
                .pending
                .iter()
                .any(|(_, id, _)| *id == folder.system.id),
            _ => self.busy(),
        }
    }

    pub fn result(&mut self) -> Option<Completion> {
        let result = match self.results.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
        };
        let (path, _, action) = self.pending.pop_front()?;
        Some(Completion {
            path,
            action,
            result,
        })
    }
}

#[test]
fn shutdown_stops_waiting_when_a_write_is_stuck() {
    let (result, results) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let (send, _jobs) = tokio::sync::mpsc::channel(8);
        drop(Saves {
            send: Some(send),
            pending: [(PathBuf::from("A.gb"), "gb".into(), Action::Favorite(true))].into(),
            results,
            workers: Vec::new(),
            publication: Arc::default(),
        });
        let _ = done.send(());
    });
    let finished = completed.recv_timeout(Duration::from_secs(3));
    drop(result);
    assert!(finished.is_ok());
}

impl Drop for Saves {
    fn drop(&mut self) {
        self.send.take();
        // One deadline for the entire queue. A stuck filesystem call cannot
        // be cancelled; don't let removable storage trap the host at shutdown.
        let deadline = Instant::now() + Duration::from_secs(2);
        for _ in &self.pending {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.results.recv_timeout(remaining) {
                Ok(Ok(_)) => (),
                Ok(Err(error)) => {
                    let _ = writeln!(
                        io::stderr(),
                        "Retroflux: library save failed at shutdown: {error}"
                    );
                }
                Err(error) => {
                    let _ = writeln!(
                        io::stderr(),
                        "Retroflux: library saves outstanding at shutdown: {error}"
                    );
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> io::Result<(tempfile::TempDir, Catalog, Game)> {
        let home = tempfile::tempdir()?;
        let root = home.path().join("roms");
        let state = home.path().join("state");
        fs::create_dir(&state)?;
        fs::create_dir(home.path().join("ES-DE"))?;
        fs::create_dir_all(root.join("gb"))?;
        fs::write(root.join("gb/A.gb"), [])?;
        let catalog = Catalog::open_working(root, Default::default(), &state)?;
        let game = catalog.games(&["gb"]).next().unwrap()?;
        Ok((home, catalog, game))
    }

    fn wait(mut ready: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < until, "save worker did not make progress");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn completion(saves: &mut Saves) -> io::Result<Committed> {
        let mut result = None;
        wait(|| {
            result = saves.result();
            result.is_some()
        });
        result.unwrap().result
    }

    #[test]
    fn managed_commits_complete_in_order_before_automatic_publication() -> io::Result<()> {
        let (home, catalog, game) = setup()?;
        let mut saves = Saves::new(catalog.clone(), true, Wake::default())?;
        saves.push(game.clone(), Action::Favorite(true))?;
        saves.push(game, Action::Started(SystemTime::now()))?;
        let first = completion(&mut saves)?;
        assert!(first.game.is_favorite());
        assert_eq!(first.game.play_count(), 0);
        let second = completion(&mut saves)?;
        assert!(second.game.is_favorite());
        assert_eq!(second.game.play_count(), 1);
        assert!(catalog.publication_pending()?);
        wait(|| !saves.needs_poll());
        assert!(!catalog.publication_pending()?);
        let xml = fs::read_to_string(home.path().join("ES-DE/gamelists/gb/gamelist.xml"))?;
        assert!(xml.contains("<favorite>true</favorite>"));
        assert!(xml.contains("<playcount>1</playcount>"));
        saves.shutdown()
    }

    #[test]
    fn failed_checkpoint_is_visible_until_a_later_batch_succeeds() -> io::Result<()> {
        let (home, catalog, game) = setup()?;
        let mut saves = Saves::new(catalog.clone(), true, Wake::default())?;
        saves.push(game.clone(), Action::Favorite(true))?;
        completion(&mut saves)?;
        let obstacle = home.path().join("ES-DE/gamelists");
        fs::write(&obstacle, [])?;
        wait(|| saves.publication_failed());
        assert!(catalog.publication_pending()?);
        fs::remove_file(obstacle)?;
        saves.push(game, Action::Favorite(false))?;
        wait(|| !saves.publication_failed());
        assert!(!catalog.publication_pending()?);
        saves.shutdown()
    }

    #[test]
    fn shutdown_reports_unpolled_errors_but_drains_and_releases_the_session() -> io::Result<()> {
        let (home, catalog, game) = setup()?;
        let mut saves = Saves::new(catalog, true, Wake::default())?;
        let mut invalid = game.clone();
        invalid.path = home.path().join("outside.gb");
        saves.push(invalid, Action::Favorite(true))?;
        saves.push(game, Action::Started(SystemTime::now()))?;
        assert!(saves.shutdown().is_err());
        let reopened = Catalog::open_working(
            home.path().join("roms"),
            Default::default(),
            &home.path().join("state"),
        )?;
        assert_eq!(reopened.games(&["gb"]).next().unwrap()?.play_count(), 1);
        Ok(())
    }

    #[test]
    fn manual_session_leaves_publication_to_its_owner() -> io::Result<()> {
        let (home, catalog, game) = setup()?;
        let mut saves = Saves::new(catalog.clone(), false, Wake::default())?;
        saves.push(game.clone(), Action::Favorite(true))?;
        completion(&mut saves)?;
        thread::sleep(Duration::from_millis(700));
        assert!(catalog.publication_pending()?);
        saves.push(game, Action::Started(SystemTime::now()))?;
        saves.shutdown()?;
        assert!(catalog.publication_pending()?);
        catalog.flush_working()?;
        drop(catalog);
        let direct = Catalog::new(home.path().join("roms"), Default::default());
        let game = direct.games(&["gb"]).next().unwrap()?;
        assert!(game.is_favorite());
        assert_eq!(game.play_count(), 1);
        Ok(())
    }
}
