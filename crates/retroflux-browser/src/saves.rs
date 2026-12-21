//! One ordered writer per session. A game can start and finish before the
//! browser polls even once; neither update may depend on the UI running.
use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

use super::*;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Favorite(bool),
    Started(SystemTime),
    Finished(SystemTime, Duration),
}

impl Action {
    pub fn failure(self) -> Notice {
        match self {
            Self::Favorite(_) => Notice::FavoritesSave,
            _ => Notice::RecentSave,
        }
    }
}

pub(super) struct Saves {
    send: Option<mpsc::Sender<(Game, Action)>>,
    pending: VecDeque<(PathBuf, String, Action)>,
    results: Receiver<io::Result<Game>>,
}

impl Saves {
    pub fn new(catalog: Catalog) -> io::Result<Self> {
        let (send, jobs) = mpsc::channel::<(Game, Action)>();
        let (done, results) = mpsc::channel();
        thread::Builder::new()
            .name("retroflux-library".into())
            .spawn(move || {
                for (game, action) in jobs {
                    let result = match action {
                        Action::Favorite(value) => catalog.set_favorite(&game, value),
                        Action::Started(when) => catalog.record_play(&game, when),
                        Action::Finished(when, duration) => {
                            catalog.finish_play(&game, when, duration)
                        }
                    };
                    if done.send(result).is_err() {
                        break; // Host exceeded its shutdown deadline.
                    }
                }
            })?;
        Ok(Self {
            send: Some(send),
            pending: VecDeque::new(),
            results,
        })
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
            .send((game, action))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.pending.push_back(key);
        Ok(())
    }

    pub fn favorite(&self, game: &Game) -> Option<bool> {
        self.pending
            .iter()
            .rev()
            .find_map(|(path, _, action)| match action {
                Action::Favorite(value) if path == &game.path => Some(*value),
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

    pub fn result(&mut self) -> Option<Result<Game, Notice>> {
        let result = match self.results.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
        };
        let (_, _, action) = self.pending.pop_front()?;
        Some(result.map_err(|_| action.failure()))
    }
}

#[test]
fn shutdown_stops_waiting_when_a_write_is_stuck() {
    let (result, results) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let (send, _jobs) = mpsc::channel();
        drop(Saves {
            send: Some(send),
            pending: [(PathBuf::from("A.gb"), "gb".into(), Action::Favorite(true))].into(),
            results,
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
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        for _ in &self.pending {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if self.results.recv_timeout(remaining).is_err() {
                break;
            }
        }
    }
}
