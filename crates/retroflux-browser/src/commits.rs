//! A completion belongs to one browser and one poll event. Project cards
//! before deriving membership and order: indexed anchors must see the new
//! activity, but a metadata event must still expose the old row identities.
use super::*;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::collections::HashMap;
use std::convert::Infallible;

// Only the publishing owner fills these slots. Neither payload survives
// its synchronous publication or needs cloning for the worker.
pub(super) struct Commits {
    source: SharedSubjectMutRef<'static, Browser, Infallible>,
    activity: Option<saves::Completion>,
    metadata: Vec<retroflux_metadata::Change>,
}

impl Commits {
    fn saved(&self) -> Option<(&retroflux_library::Committed, Action)> {
        let done = self.activity.as_ref()?;
        Some((done.result.as_ref().ok()?, done.action))
    }

    pub(super) fn take_descriptions(&mut self) -> impl Iterator<Item = Game> {
        self.metadata
            .iter_mut()
            .filter_map(|change| change.descriptions.take())
    }
}

impl Default for Commits {
    fn default() -> Self {
        let source: SharedSubjectMutRef<'static, Browser, Infallible> = Shared::subject_mut_ref();
        source
            .clone()
            .filter(|b| b.commits.saved().is_some())
            .subscribe(Browser::project_activity);
        source
            .clone()
            .filter(|b| {
                b.commits
                    .saved()
                    .is_some_and(|(_, action)| !matches!(action, Action::Favorite(_)))
            })
            .subscribe(|b| b.shortcut(Location::Recent));
        source
            .clone()
            .filter(|b| {
                b.commits
                    .saved()
                    .is_some_and(|(saved, _)| saved.game.is_favorite())
            })
            .subscribe(|b| b.shortcut(Location::Favorites));
        source
            .clone()
            .filter(|b| {
                b.commits.saved().is_some_and(|(saved, _)| {
                    b.page.location == Location::Root
                        || b.page.location.contains_games_from(&saved.game.path)
                })
            })
            .subscribe(Browser::refresh_indexed);
        // Membership waits for the last result, even when it failed.
        source
            .clone()
            .filter(|b| b.page.location == Location::Favorites && b.commits.activity.is_some())
            .subscribe(Browser::settle_favorite);
        let metadata = source
            .clone()
            .filter(|b| b.commits.metadata.iter().any(|c| c.descriptions.is_some()));
        metadata.clone().subscribe(Browser::project_descriptions);
        metadata
            .filter(|b| matches!(b.page.listing, Listing::Window(_)))
            .subscribe(Browser::update_indexed_descriptions);
        Self {
            source,
            activity: None,
            metadata: Vec::new(),
        }
    }
}

// The active worker snapshot and all resident views use the same physical
// identity and title membership rules. Merge each snapshot once per batch.
pub(super) struct Descriptions<'a>(HashMap<&'a Path, &'a Game>);

impl<'a> Descriptions<'a> {
    pub(super) fn new(games: impl IntoIterator<Item = &'a Game>) -> Self {
        Self(
            games
                .into_iter()
                .map(|game| (game.path.as_path(), game))
                .collect(),
        )
    }

    fn patch(&self, game: &mut Game) -> bool {
        let Some(saved) = self.0.get(game.path.as_path()) else {
            return false;
        };
        game.merge_descriptions(saved);
        true
    }

    pub(super) fn merge<'b>(
        &self,
        entries: impl IntoIterator<Item = &'b mut Entry>,
        arrange: &Arrange,
    ) -> bool {
        let mut removed = false;
        for game in entries.into_iter().filter_map(Entry::play_target_mut) {
            if self.patch(game) && matches!(arrange, Arrange::Search(_)) && arrange.excludes(game) {
                removed = true;
            }
        }
        removed
    }

    pub(super) fn gains(&self, excluded: &HashSet<PathBuf>, arrange: &Arrange) -> bool {
        self.0
            .values()
            .any(|game| excluded.contains(&game.path) && !arrange.excludes(game))
    }
}

impl Browser {
    pub(super) fn complete_activity(&mut self, done: saves::Completion) {
        let failure = done.result.is_err().then(|| saves::failure(done.action));
        self.commits.activity = Some(done);
        self.commits.source.clone().next(self);
        self.commits.activity = None;
        if failure.is_some() {
            self.notice = failure;
        }
    }

    pub(super) fn complete_metadata(&mut self, changes: Vec<retroflux_metadata::Change>) {
        self.commits.metadata = changes;
        self.commits.source.clone().next(self);
        for change in std::mem::take(&mut self.commits.metadata) {
            if change.artwork {
                self.artwork.invalidate(&change.path);
            }
            self.metadata.changes.push(change.path);
        }
    }

    fn project_activity(&mut self) {
        let (saved, action) = self.commits.saved().unwrap();
        self.revision = self.revision.wrapping_add(1);
        self.root_counts.activity_changed(action);
        if let Some(game) = &mut self.details
            && game.path == saved.game.path
        {
            apply_activity(game, &saved.game);
        }
        for page in self.parents.iter_mut().chain([&mut self.page]) {
            if let Some(parent) = &saved.parent {
                page.refresh_folder(parent);
            }
            // An ancestor can retain a link to a nested game behind Back.
            if page.location.contains_games_from(&saved.game.path) {
                page.refresh_game(&saved.game, action);
                // A replacement already in flight may predate this commit.
                if page.refilter == Some(Refilter::Reading) {
                    page.refilter = Some(Refilter::Reopen);
                }
            }
        }
    }

    fn project_descriptions(&mut self) {
        let descriptions = Descriptions::new(
            self.commits
                .metadata
                .iter()
                .filter_map(|c| c.descriptions.as_ref()),
        );
        if let Some(game) = &mut self.details {
            descriptions.patch(game);
        }
        for page in self.parents.iter_mut().chain([&mut self.page]) {
            if let Some(link) = page.location.link_mut() {
                descriptions.patch(link);
            }
            match &mut page.listing {
                Listing::Ready(entries) => {
                    let removed = descriptions.merge(entries, &page.arrange);
                    if descriptions.gains(&page.excluded, &page.arrange) {
                        page.refilter = Some(Refilter::Reopen);
                    } else if removed {
                        page.refilter = Some(Refilter::Remove);
                    }
                }
                Listing::Window(window) => {
                    descriptions.merge(window.rows.values_mut(), &Arrange::Default);
                }
                _ => (),
            }
        }
    }

    fn shortcut(&mut self, location: Location) {
        let root = self.parents.first_mut().unwrap_or(&mut self.page);
        let Listing::Ready(entries) = &mut root.listing else {
            return;
        };
        if location == Location::Recent {
            if !matches!(entries.first(), Some(Entry::Folder(Location::Recent))) {
                entries.insert(0, Entry::Folder(location));
                root.index += 1;
            }
        } else if !entries
            .iter()
            .any(|e| matches!(e, Entry::Folder(Location::Favorites)))
        {
            let at = entries.len()
                - usize::from(matches!(
                    entries.last(),
                    Some(Entry::Folder(Location::AllGames))
                ));
            entries.insert(at, Entry::Folder(location));
            if root.index >= at {
                root.index += 1;
            }
        }
    }

    // Keep the committed snapshot in its original slot while a later toggle
    // can still restore it. Even a failed final write must settle membership.
    fn settle_favorite(&mut self) {
        let path = &self.commits.activity.as_ref().unwrap().path;
        if self.saves.as_ref().and_then(|s| s.favorite(path)).is_some() {
            return;
        }
        let Listing::Ready(entries) = &mut self.page.listing else {
            return;
        };
        let Some(row) = entries.iter().position(
            |entry| matches!(entry, Entry::Game(g) if &g.path == path && !g.is_favorite()),
        ) else {
            return;
        };
        entries.remove(row);
        if row == self.page.index {
            self.details = None;
        }
        if entries.is_empty() {
            self.back();
        } else {
            self.page.index =
                (self.page.index - usize::from(row < self.page.index)).min(entries.len() - 1);
            self.remember();
        }
    }
}
