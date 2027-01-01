//! One synchronous graph per library. A transition first reduces the owner's
//! state, then lends it to independent effect subscribers. No subscriber
//! captures the owner or posts back into this graph. Worker replies enter on
//! a later turn, through the normal host wake path.
use super::{Listing, Menu, MetadataScope, Overlay, Update, metadata_visible};
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};
use std::convert::Infallible;
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Surface {
    #[default]
    Library,
    Setup,
    Game,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Damage {
    #[default]
    None,
    // Keep the visible hit targets alive, including a held pointer.
    Paint,
    // Existing messages can refer to another game or geometry now.
    Targets,
}

pub(crate) enum Action {
    Waker(super::HostWake),
    Activity(bool),
    Surface(Surface),
    Authorize(MetadataScope),
    Input,
    Geometry,
    Theme,
    Poll {
        browser: Option<Update>,
        visual: bool,
    },
    LaidOut,
}

#[derive(Default)]
pub(super) struct Lifecycle {
    pub(super) surface: Surface,
    pub(super) suspended: bool,
    pub(super) scope: MetadataScope,
}

impl Lifecycle {
    fn visible(&self) -> bool {
        !self.suspended && self.surface == Surface::Library
    }
}

pub(super) struct Presentation {
    source: SharedSubjectMutRef<'static, Menu, Infallible>,
    pub(super) lifecycle: Lifecycle,
    pending: Damage,
    rows_version: u64,
    // Immutable committed viewport. Animated paints normally reuse the same
    // allocation, and polling never clones the layout scratch buffer.
    rows: Arc<[usize]>,
    theme_version: u64,
    wake_version: u64,
}

// Even at the same offset a fill can resolve a placeholder, or a replacement
// can change every game. Queued can advance without a visible repaint.
#[derive(PartialEq)]
struct Selection {
    version: u64,
    depth: usize,
    index: usize,
    queued: bool,
}

impl Menu {
    pub(crate) fn damage(&self) -> Damage {
        self.presentation.pending
    }

    pub(crate) fn transition_view(&mut self, action: Action) -> Damage {
        use Damage::{None as Clean, Paint, Targets};
        let damage = match action {
            Action::Waker(wake) => {
                self.wake = Some(wake);
                self.presentation.wake_version = self.presentation.wake_version.wrapping_add(1);
                Clean
            }
            Action::Activity(active) => {
                if self.presentation.lifecycle.suspended != active {
                    return Clean;
                }
                self.presentation.lifecycle.suspended = !active;
                Targets
            }
            Action::Surface(surface) => {
                self.presentation.lifecycle.surface = surface;
                Targets
            }
            Action::Authorize(scope) => {
                self.presentation.lifecycle.scope = scope;
                Clean
            }
            Action::Theme => {
                self.presentation.theme_version = self.presentation.theme_version.wrapping_add(1);
                Targets
            }
            Action::Input | Action::Geometry => Targets,
            Action::Poll { browser, visual } => {
                let change = match browser {
                    Some(Update::Listing) => {
                        self.validate_actions();
                        Targets
                    }
                    Some(Update::Rows | Update::Notice) => Paint,
                    Some(Update::Artwork) if self.artwork_visible() => Paint,
                    Some(Update::Metadata)
                        if self.presentation.lifecycle.visible()
                            && self.browser.as_ref().is_some_and(|b| {
                                metadata_visible(b, &self.visible_rows, b.metadata_changes())
                            }) =>
                    {
                        Paint
                    }
                    _ => Clean,
                };
                if matches!(
                    browser,
                    Some(Update::Listing | Update::Rows | Update::Metadata)
                ) && change != Clean
                {
                    self.presentation.rows_version = self.presentation.rows_version.wrapping_add(1);
                }
                if visual { change.max(Paint) } else { change }
            }
            Action::LaidOut => {
                self.presentation.pending = Clean;
                if self.presentation.rows.as_ref() != self.visible_rows {
                    self.presentation.rows = Arc::from(self.visible_rows.as_slice());
                }
                Clean
            }
        };
        if damage == Targets {
            self.visible_rows.clear();
            if !self.presentation.rows.is_empty() {
                self.presentation.rows = Arc::default();
            }
        }
        self.presentation.pending = self.presentation.pending.max(damage);
        self.presentation.source.clone().next(self);
        damage
    }

    fn selection(&self) -> Option<Selection> {
        let b = self.browser.as_ref()?;
        Some(Selection {
            version: self.presentation.rows_version,
            depth: b.depth(),
            index: b.index(),
            queued: matches!(b.listing(), Listing::Queued),
        })
    }

    fn artwork_visible(&self) -> bool {
        self.presentation.lifecycle.visible()
            && self.theme.is_none()
            && matches!(self.overlay(), Overlay::None | Overlay::Actions)
            && !self.starting()
    }

    fn metadata_visible(&self) -> bool {
        self.presentation.lifecycle.visible() && self.overlay() == Overlay::None
    }

    fn metadata_rows(&self) -> Option<&Arc<[usize]>> {
        (self.presentation.lifecycle.scope == MetadataScope::Library && self.metadata_visible())
            .then_some(&self.presentation.rows)
    }

    fn publish_metadata(&mut self) {
        let visible = self.metadata_visible();
        let scope = self.presentation.lifecycle.scope;
        let rows = self.metadata_rows().cloned();
        let rows = rows.as_deref().unwrap_or_default();
        // Never send fixture filenames to a provider, even in background jobs.
        #[cfg(test)]
        {
            self.last_metadata = Some((scope, visible, rows.to_vec()));
        }
        #[cfg(not(test))]
        {
            let browser = self.browser.as_mut().unwrap();
            match scope {
                MetadataScope::Nearby => browser.request_nearby_metadata(visible),
                MetadataScope::Library => browser.request_library_metadata(visible, rows),
                MetadataScope::Local => unreachable!(),
            }
        }
    }
}

impl Default for Presentation {
    fn default() -> Self {
        let source: SharedSubjectMutRef<'static, Menu, Infallible> = Shared::subject_mut_ref();
        // A fresh library owns a fresh graph. Rebind only the producer that
        // changed: reconnecting the browser itself posts a notification.
        source
            .clone()
            .filter(|m| m.wake.is_some() && m.browser.is_some())
            .distinct_until_key_changed(|m| m.presentation.wake_version)
            .subscribe(|m| {
                let wake = m.wake.clone().unwrap();
                m.browser.as_mut().unwrap().set_waker(move || wake());
            });
        source
            .clone()
            .filter(|m| m.wake.is_some() && m.theme.is_some())
            .distinct_until_key_changed(|m| {
                (m.presentation.wake_version, m.presentation.theme_version)
            })
            .subscribe(|m| m.theme.as_mut().unwrap().set_waker(m.wake.clone().unwrap()));
        source
            .clone()
            .distinct_until_key_changed(|m| m.presentation.lifecycle.suspended)
            .filter(|m| m.presentation.lifecycle.suspended)
            .subscribe(|m| {
                if let Some(browser) = &m.browser {
                    browser.flush_navigation();
                }
            });
        source
            .clone()
            .distinct_until_key_changed(|m| m.selection().filter(|_| m.artwork_visible()))
            .subscribe(|m| {
                let show = m.artwork_visible();
                if let Some(browser) = &mut m.browser {
                    browser.artwork(show);
                }
            });
        source
            .clone()
            .filter(|m| m.theme.is_some())
            .distinct_until_key_changed(|m| {
                (
                    m.presentation.theme_version,
                    m.presentation.lifecycle.visible(),
                    m.picker.is_some(),
                )
            })
            .subscribe(|m| {
                let theme = m.theme.as_mut().unwrap();
                theme.suspended = !m.presentation.lifecycle.visible();
                if theme.suspended {
                    theme.stop();
                } else if m.picker.is_some() {
                    theme.hide();
                }
            });
        source
            .clone()
            .distinct_until_key_changed(|m| {
                (m.presentation.lifecycle.visible()
                    && m.browser
                        .as_ref()
                        .is_some_and(|b| matches!(b.listing(), Listing::Window(_))))
                .then(|| (m.selection(), m.presentation.rows.clone()))
            })
            .subscribe(|m| {
                // A fill may outlive the surface. Withdraw its viewport
                // even when no replacement layout will follow.
                if let Some(browser) = &mut m.browser {
                    let rows = if m.presentation.lifecycle.visible() {
                        m.presentation.rows.as_ref()
                    } else {
                        &[]
                    };
                    browser.request_rows(rows);
                }
            });
        source
            .clone()
            .filter(|m| {
                m.presentation.lifecycle.scope != MetadataScope::Local && m.browser.is_some()
            })
            .distinct_until_key_changed(|m| {
                (
                    m.presentation.lifecycle.scope,
                    m.selection().filter(|_| m.metadata_visible()),
                    m.metadata_rows().cloned(),
                )
            })
            .subscribe(Menu::publish_metadata);
        Self {
            source,
            lifecycle: Lifecycle::default(),
            pending: Damage::Targets,
            rows_version: 0,
            rows: Arc::default(),
            theme_version: 0,
            wake_version: 0,
        }
    }
}
