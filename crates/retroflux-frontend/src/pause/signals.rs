//! A pause owns two synchronous stages. Reconcile each level of the stack
//! independently, then observe focus against the committed rows. Neither
//! stage retains the menu, calls the host or depends on subscriber order.
use super::{Action, Menu, Page, Picker, Snapshot, pages};
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::convert::Infallible;
use std::sync::Arc;

type Source = SharedSubjectMutRef<'static, Menu, Infallible>;

pub(super) struct Signals {
    pages: Source,
    focus: Source,
    preview: Option<Action>,
}

// Keep immutable snapshots rather than copying all the core's strings for
// each navigation key. Only compare metadata on a new worker publication.
struct Inputs {
    page: Page,
    player: usize,
    settings: Arc<Snapshot>,
}

impl PartialEq for Inputs {
    fn eq(&self, other: &Self) -> bool {
        if self.page != other.page || self.player != other.player {
            return false;
        }
        let (a, b) = (&self.settings, &other.settings);
        if Arc::ptr_eq(a, b) {
            return true;
        }
        let (x, y) = (&a.front, &b.front);
        match self.page {
            Page::Frontend => {
                a.geometry == b.geometry
                    && x.video == y.video
                    && x.base_grid == y.base_grid
                    && x.fast == y.fast
                    && x.sound == y.sound
            }
            Page::Controls => {
                let p = self.player;
                x.pads[p] == y.pads[p]
                    && x.stick_dpad[p] == y.stick_dpad[p]
                    && a.descriptors == b.descriptors
            }
            Page::Shortcuts => x.shortcuts == y.shortcuts,
            Page::Save => a.game == b.game,
            Page::Emulator | Page::Category(_) => {
                (self.page != Page::Emulator || a.disc_picker() == b.disc_picker())
                    && a.categories == b.categories
                    && a.options == b.options
            }
            Page::Pause => unreachable!(),
        }
    }
}

impl Default for Signals {
    fn default() -> Self {
        let pages: Source = Shared::subject_mut_ref();
        pages
            .clone()
            .distinct_until_key_changed(|m| (m.settings.is_some(), m.undo))
            .subscribe(|m| m.refresh(0));
        // None rearms the same tab/category after Back. A category keeps
        // the emulator tab alive underneath it, including its own selection.
        for depth in [1, 2] {
            // Advance even on equal data: keeping the last *emitted* snapshot
            // would pin an old one and rescan all its options on every key.
            let mut previous = None;
            pages
                .clone()
                .filter(move |m| {
                    let next = m.inputs(depth);
                    let refresh = next.is_some() && next != previous;
                    previous = next;
                    refresh
                })
                .subscribe(move |m| m.refresh(depth));
        }

        let focus: Source = Shared::subject_mut_ref();
        focus
            .clone()
            .distinct_until_key_changed(|m| m.active_picker().map(Picker::count))
            .subscribe(|m| {
                let Some(count) = m.active_picker().map(Picker::count) else {
                    return;
                };
                let cursor = m.picker.as_mut().unwrap();
                // A queued Accept must never apply a picker before layout.
                if cursor.selected().is_some() {
                    cursor.fit(count, cursor.visible().len());
                }
            });
        // Save and Load share one card. Unlike RetroArch 4e43908's
        // menu_cbs_right.c:973-994, our selection commands already fetch
        // the thumbnail; only entering the card needs a separate read.
        focus
            .clone()
            .distinct_until_key_changed(|m| m.selecting_slot())
            .filter(|m| m.selecting_slot())
            .subscribe(|m| m.signals.preview = Some(Action::Preview));
        Self {
            pages,
            focus,
            preview: None,
        }
    }
}

impl Menu {
    fn inputs(&self, depth: usize) -> Option<Inputs> {
        if depth > self.parents.len() {
            return None;
        }
        let page = &self.parents.get(depth).unwrap_or(&self.panel).page;
        Some(Inputs {
            page: page.clone(),
            player: if *page == Page::Controls {
                self.player
            } else {
                0
            },
            settings: self.settings.clone()?,
        })
    }

    fn refresh(&mut self, depth: usize) {
        let active = depth == self.parents.len();
        let panel = self.parents.get_mut(depth).unwrap_or(&mut self.panel);
        let settings = self.settings.as_deref();
        if let Page::Category(key) = &panel.page {
            // An unregistered category's remaining options now live inline.
            let category =
                settings.and_then(|s| s.categories.iter().find(|c| c.key == key.as_ref()));
            if let Some(category) = category {
                panel.name.clone_from(&category.description);
            } else {
                panel.rows.clear();
                return;
            }
        }
        let rows = pages::rows(
            &panel.page,
            settings,
            self.player,
            self.capabilities,
            self.undo,
        );
        if !panel.replace(rows) && active {
            self.picker = None;
            self.confirming = None;
        }
    }

    pub(super) fn publish(&mut self) -> Option<Action> {
        // A new input or worker snapshot retires the old hit map even when
        // the row values compare equal. Paint-only layouts don't enter here.
        self.invalidate_frame();
        self.signals.pages.clone().next(self);
        if self.panel.rows.is_empty() {
            self.picker = None;
            self.back();
        }
        self.signals.focus.clone().next(self);
        self.signals.preview.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Platform, Undo, pause::Key};
    use retroflux_ui::Viewport;
    use rxrust::Context;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[test]
    fn unchanged_layouts_are_idle_and_returning_the_hud_drops_the_graph() {
        let mut ui = crate::ui::new();
        let viewport = Viewport::new(320, 240, 480., 1.).unwrap();
        for _ in 0..4 {
            let mut menu = Menu::with_ui("Test", Platform::Desktop, ui);
            let calls = Arc::new(AtomicUsize::new(0));
            let mut sizes = Vec::new();
            for stage in [&menu.signals.pages, &menu.signals.focus] {
                let seen = calls.clone();
                stage.clone().subscribe(move |_| {
                    seen.fetch_add(1, Relaxed);
                });
                sizes.push(stage.inner().subscriber_count());
            }
            menu.sync(None, Some(Undo::Save), &Default::default(), None);
            for _ in 0..12 {
                menu.sync(None, Some(Undo::Save), &Default::default(), None);
                menu.layout(viewport, Some("Saved"));
            }
            assert_eq!(calls.load(Relaxed), 2);
            for key in [Key::Down, Key::Down, Key::Up, Key::First] {
                menu.dispatch(key, false, |_| {});
            }
            assert_eq!(calls.load(Relaxed), 10);
            assert_eq!(
                sizes,
                [
                    menu.signals.pages.inner().subscriber_count(),
                    menu.signals.focus.inner().subscriber_count()
                ]
            );
            ui = menu.into_ui();
            assert_eq!(Arc::strong_count(&calls), 1);
        }
    }
}
