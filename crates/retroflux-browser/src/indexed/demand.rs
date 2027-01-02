//! Synchronous, per-browser query graph. The worker owns the order; the
//! browser owns intent, including a viewport that can change during a read.
//! Like RetroArch 4e43908 menu_driver.c:18600–18640, restore identity before
//! interpreting an offset in a replacement list. Here the anchor is physical.
use super::*;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::convert::Infallible;

pub(super) enum Change<'a> {
    Enter(Anchor),
    Commit,
    Retry,
    Move,
    Jump(Option<bool>),
    Viewport(&'a [usize]),
    Installed { jumped: bool },
    Filled { resolved: bool },
}

pub(super) struct Demand {
    source: SharedSubjectMutRef<'static, Browser, Infallible>,
    // An edge on this publication, not a second catalog revision. Commits
    // and retries reopen even when the SQL and anchor are identical.
    reopen: bool,
    anchor: Anchor,
    pub(super) last_index: usize,
    pub(super) group: Option<bool>,
    pub(super) visible: Vec<usize>,
    viewport: Vec<usize>,
}

impl Default for Demand {
    fn default() -> Self {
        let source: SharedSubjectMutRef<'static, Browser, Infallible> = Shared::subject_mut_ref();
        source
            .clone()
            .filter(|b| b.indexed.as_ref().unwrap().demand.reopen)
            .subscribe(|b| {
                let state = b.indexed.as_mut().unwrap();
                state.send(Target::Open(Box::new(Open {
                    location: b.page.location.clone(),
                    arrange: b.page.arrange.clone(),
                    anchor: state.demand.anchor.clone(),
                    fallback: b.page.rebased(state.demand.last_index, None),
                })));
            });
        // A jump is relative to the resolved order, never the stale one.
        // Going through None rearms the same jump after a refresh or cancel.
        source
            .clone()
            .distinct_until_key_changed(|b| b.eligible_jump())
            .subscribe(|b| {
                let jump = b.eligible_jump();
                let state = b.indexed.as_mut().unwrap();
                if let Some((index, forward)) = jump {
                    state.send(Target::Group { index, forward });
                } else if matches!(state.pending, Some(Target::Group { .. })) {
                    state.pending = None;
                    state.worker.as_mut().unwrap().discard();
                }
            });
        source
            .clone()
            .filter(|b| {
                matches!(b.page.listing, Listing::Window(_))
                    && matches!(
                        b.indexed.as_ref().unwrap().pending,
                        None | Some(Target::Fill(_))
                    )
            })
            .subscribe(Browser::fill_window);
        Self {
            source,
            reopen: false,
            anchor: Anchor::First,
            last_index: 0,
            group: None,
            visible: Vec::new(),
            viewport: Vec::new(),
        }
    }
}

impl Page {
    // A committed title batch may remove the anchor before its own
    // notification arrives. Count that row only once, even if also notified.
    pub(super) fn rebased(&self, index: usize, filtered: Option<usize>) -> usize {
        let Listing::Window(window) = &self.listing else {
            return index;
        };
        let removed = window.rows.range(..index).filter(|(row, entry)| {
            Some(**row) == filtered || matches!(entry, Entry::Game(game) if
                (self.location == Location::Favorites && !game.is_favorite()) || self.arrange.excludes(game))
        });
        index - removed.count()
    }
}

impl Demand {
    fn replace_viewport(&mut self, rows: &[usize]) -> bool {
        rows[..rows.len().min(MAX_VISIBLE)].clone_into(&mut self.viewport);
        self.viewport.sort_unstable();
        self.viewport.dedup();
        if self.viewport == self.visible {
            return false;
        }
        std::mem::swap(&mut self.viewport, &mut self.visible);
        true
    }

    fn anchor(&mut self, page: &Page, root: &Path) {
        if page.listing.count() == Some(0) {
            self.anchor = Anchor::First;
            return;
        }
        if page.selected().is_some() {
            self.last_index = page.index;
        }
        // A membership change can remove the last resolved game while the
        // cursor crosses a gap. Recheck it before replaying the movement.
        if let Some(entry) = page.listing.get(self.last_index) {
            self.anchor = match entry {
                // A renamed game can still be checked against the search's
                // unfiltered scope. Only activity edits remove it from that
                // scope itself, with no path to verify in the new query.
                Entry::Game(game)
                    if (page.location == Location::Favorites && !game.is_favorite())
                        || (page.arrange == Arrange::Unplayed && game.play_count() != 0) =>
                {
                    Anchor::Removed(page.rebased(self.last_index, None))
                }
                _ => match entry.path() {
                    Some(path) => Anchor::Identity(path.to_owned()),
                    None => Anchor::History(History::key(root, entry), false),
                },
            };
        }
    }
}

impl Browser {
    fn eligible_jump(&self) -> Option<(usize, bool)> {
        let state = self.indexed.as_ref()?;
        if matches!(
            state.pending,
            Some(Target::Open(_) | Target::Descriptions(_))
        ) {
            return None;
        }
        state.demand.group.map(|forward| (self.page.index, forward))
    }

    pub(super) fn change_order(&mut self, change: Change<'_>) {
        let state = self.indexed.as_mut().unwrap();
        let demand = &mut state.demand;
        if matches!(
            change,
            Change::Enter(_) | Change::Move | Change::Commit | Change::Jump(Some(_))
        ) {
            state.retries = 0;
        }
        demand.reopen = matches!(change, Change::Enter(_) | Change::Commit | Change::Retry);
        match change {
            Change::Enter(anchor) => {
                demand.anchor = anchor;
                demand.last_index = 0;
                demand.group = None;
                demand.visible.clear();
            }
            Change::Commit => {
                demand.anchor(&self.page, &self.root);
            }
            Change::Retry => {
                state.retries += 1;
            }
            Change::Move => {
                demand.group = None;
                demand.visible.clear();
                demand.anchor(&self.page, &self.root);
                demand.reopen = matches!(&state.pending, Some(Target::Open(open)) if open.anchor != demand.anchor);
            }
            Change::Jump(group) => {
                if demand.group == group {
                    return;
                }
                demand.group = group;
            }
            Change::Viewport(rows) => {
                if !demand.replace_viewport(rows) {
                    return;
                }
            }
            Change::Installed { jumped } => {
                if jumped || !matches!(&self.page.listing, Listing::Window(w) if w.total > 0) {
                    demand.group = None;
                    demand.visible.clear();
                }
                demand.anchor(&self.page, &self.root);
            }
            Change::Filled { resolved } => {
                if resolved {
                    demand.anchor(&self.page, &self.root);
                }
            }
        }
        demand.source.clone().next(self);
    }

    fn fill_window(&mut self) {
        let Listing::Window(window) = &self.page.listing else {
            return;
        };
        let state = self.indexed.as_mut().unwrap();
        let index = self.page.index;
        let visible = &state.demand.visible;
        let missing = |i: &usize| *i < window.total && !window.rows.contains_key(i);
        // Don't starve an in-flight selection by replacing it on every
        // animated layout. Its reply will reconcile the latest viewport.
        if let Some(Target::Fill(indices)) = &state.pending
            && (!missing(&index) || indices.binary_search(&index).is_ok())
        {
            return;
        }
        if !visible.iter().any(missing) && !halo(index, window.total, HALO / 2).any(|i| missing(&i))
        {
            state.retries = 0;
            return;
        }
        let mut indices: Vec<_> = halo(index, window.total, HALO)
            .chain(visible.iter().copied())
            .filter(missing)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        state.send(Target::Fill(indices));
    }
}

#[test]
fn viewport_is_bounded_and_compared_as_a_set() {
    let mut demand = Demand::default();
    assert!(demand.replace_viewport(&[23, 0, 1, 23]));
    assert!(!demand.replace_viewport(&[1, 23, 1, 0]));
    assert_eq!(demand.visible, [0, 1, 23]);
    let oversized = (0..MAX_VISIBLE + 3).collect::<Vec<_>>();
    assert!(demand.replace_viewport(&oversized));
    assert_eq!(demand.visible.len(), MAX_VISIBLE);
    assert!(!demand.replace_viewport(&oversized[..MAX_VISIBLE]));
    assert!(demand.replace_viewport(&[]));
    assert!(demand.visible.is_empty());
}
