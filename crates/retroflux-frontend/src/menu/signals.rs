//! Two synchronous publication points: focus before painting, viewport after
//! layout. Observers borrow the owner for this turn only. They may submit work
//! but never publish recursively; completions come back through Browser::poll.
//! Shared keeps the menu movable. No timed operators or runtime entry here.
use super::{Listing, Menu, MetadataScope, Overlay};
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::convert::Infallible;

type Source = SharedSubjectMutRef<'static, Menu, Infallible>;

pub(super) struct Signals {
    focus: Source,
    viewport: Source,
}

// Offsets alone don't identify the selected game. A replacement can change
// every row, and a fill can resolve a placeholder without moving focus.
#[derive(PartialEq)]
struct Selection {
    version: u64,
    depth: usize,
    index: usize,
    // Opening a writable catalog can advance Queued to Reading without paint.
    queued: bool,
}

impl Menu {
    fn selection(&self) -> Option<Selection> {
        let b = self.browser.as_ref()?;
        Some(Selection {
            version: self.rows_version,
            depth: b.depth(),
            index: b.index(),
            queued: matches!(b.listing(), Listing::Queued),
        })
    }

    pub(super) fn publish_focus(&mut self) {
        self.signals.focus.clone().next(self);
    }

    pub(super) fn publish_viewport(&mut self) {
        self.signals.viewport.clone().next(self);
    }

    fn metadata_visible(&self) -> bool {
        !self.obscured && !self.suspended && self.overlay() == Overlay::None
    }

    fn metadata_rows(&self) -> &[usize] {
        if self.metadata_scope == MetadataScope::Library && self.metadata_visible() {
            &self.visible_rows
        } else {
            &[]
        }
    }

    fn publish_metadata(&mut self) {
        let visible = self.metadata_visible();
        // Never send fixture filenames to a provider, even in background jobs.
        #[cfg(test)]
        {
            self.last_metadata =
                Some((self.metadata_scope, visible, self.metadata_rows().to_vec()));
        }
        #[cfg(not(test))]
        {
            let browser = self.browser.as_mut().unwrap();
            match self.metadata_scope {
                MetadataScope::Nearby => browser.request_nearby_metadata(visible),
                MetadataScope::Library => browser.request_library_metadata(
                    visible,
                    if visible { &self.visible_rows } else { &[] },
                ),
                MetadataScope::Local => unreachable!(),
            }
        }
    }
}

impl Default for Signals {
    fn default() -> Self {
        // The subjects own their subscriptions for exactly one library session.
        // No observer captures the menu, the source, or a host wake handle.
        let focus: Source = Shared::subject_mut_ref();
        let viewport: Source = Shared::subject_mut_ref();
        focus
            .clone()
            .distinct_until_key_changed(|m| m.selection().filter(|_| m.artwork_visible()))
            .subscribe(|m| {
                let show = m.artwork_visible();
                if let Some(browser) = &mut m.browser {
                    browser.artwork(show);
                }
            });
        focus
            .clone()
            .filter(|m| m.theme.is_some())
            .distinct_until_key_changed(|m| (m.suspended, m.obscured, m.picker.is_some()))
            .subscribe(|m| {
                let theme = m.theme.as_mut().unwrap();
                theme.suspended = m.suspended || m.obscured;
                if theme.suspended {
                    theme.stop();
                } else if m.picker.is_some() {
                    theme.hide();
                }
            });
        viewport
            .clone()
            .filter(|m| {
                m.browser
                    .as_ref()
                    .is_some_and(|b| matches!(b.listing(), Listing::Window(_)))
            })
            .distinct_until_key_changed(|m| (m.selection(), m.visible_rows.clone()))
            .subscribe(|m| m.browser.as_mut().unwrap().request_rows(&m.visible_rows));
        viewport
            .clone()
            .filter(|m| m.metadata_scope != MetadataScope::Local && m.browser.is_some())
            .distinct_until_key_changed(|m| {
                (
                    m.metadata_scope,
                    m.selection().filter(|_| m.metadata_visible()),
                    m.metadata_rows().to_vec(),
                )
            })
            .subscribe(Menu::publish_metadata);
        Self { focus, viewport }
    }
}
