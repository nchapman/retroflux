//! One ordered writer per session. A game can start and finish before the
//! browser polls even once; neither update may depend on the UI running.
use super::*;
use retroflux_library::{Committed, Enrichment};
use std::collections::VecDeque;
use std::io::Write;
use std::time::Duration;

pub(super) fn failure(action: Action) -> Notice {
    match action {
        Action::Favorite(_) => Notice::FavoritesSave,
        _ => Notice::RecentSave,
    }
}

pub(super) enum Edit {
    Activity(Action),
    Metadata(Box<Enrichment>),
}

pub(super) struct Completion {
    pub path: PathBuf,
    pub action: Option<Action>,
    pub result: io::Result<Option<Committed>>,
}

pub(super) struct Saves {
    send: Option<mpsc::Sender<(Game, Edit)>>,
    pending: VecDeque<(PathBuf, String, Option<Action>)>,
    results: Receiver<io::Result<Option<Committed>>>,
}

impl Saves {
    pub fn new(catalog: Catalog) -> io::Result<Self> {
        let (send, jobs) = mpsc::channel::<(Game, Edit)>();
        let (done, results) = mpsc::channel();
        thread::Builder::new()
            .name("retroflux-library".into())
            .spawn(move || {
                for (game, edit) in jobs {
                    let result = match edit {
                        Edit::Activity(action) => catalog.commit(&game, action).map(Some),
                        Edit::Metadata(data) => catalog.enrich(&game, &data),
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

    pub fn push(&mut self, game: Game, edit: Edit) -> io::Result<()> {
        let action = match &edit {
            Edit::Activity(action) => Some(*action),
            Edit::Metadata(_) => None,
        };
        // Bound both requests and unpolled results. Reserve room to record
        // the next launch and return even during a burst of favorite edits.
        let limit = match action {
            None => 5,
            Some(Action::Favorite(_)) => 6,
            Some(Action::Started(_)) => 7,
            Some(Action::Finished(..)) => 8,
        };
        if self.pending.len() >= limit {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let key = (game.path.clone(), game.system.id.clone(), action);
        self.send
            .as_ref()
            .unwrap()
            .send((game, edit))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.pending.push_back(key);
        Ok(())
    }

    pub fn favorite(&self, game_path: &Path) -> Option<bool> {
        self.pending
            .iter()
            .rev()
            .find_map(|(path, _, action)| match action {
                Some(Action::Favorite(value)) if path == game_path => Some(*value),
                _ => None,
            })
    }

    pub fn saving_metadata(&self, game_path: &Path) -> bool {
        self.pending
            .iter()
            .any(|(path, _, action)| action.is_none() && path == game_path)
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
                .any(|(_, id, action)| action.is_some() && *id == folder.system.id),
            _ => self.pending.iter().any(|(_, _, action)| action.is_some()),
        }
    }

    pub fn result(&mut self, reading: bool) -> Option<Completion> {
        // An automatic download doesn't change membership. Let the listing
        // arrive first, then apply its committed snapshot to the new rows.
        if reading && self.pending.front()?.2.is_none() {
            return None;
        }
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
        let (send, _jobs) = mpsc::channel();
        drop(Saves {
            send: Some(send),
            pending: [(
                PathBuf::from("A.gb"),
                "gb".into(),
                Some(Action::Favorite(true)),
            )]
            .into(),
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
