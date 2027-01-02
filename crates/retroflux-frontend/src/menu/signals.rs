//! One synchronous graph per library. A transition first reduces the owner's
//! state, then lends it to independent effect subscribers. No subscriber
//! captures the owner or posts back into this graph. Worker replies enter on
//! a later turn, through the normal host wake path.
use super::{Listing, Menu, MetadataScope, Overlay, Update, browser_view, metadata_visible};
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

impl Presentation {
    pub(super) fn theme_changed(&mut self) {
        self.theme_version = self.theme_version.wrapping_add(1);
    }
}

impl Menu {
    pub(crate) fn damage(&self) -> Damage {
        self.presentation.pending
    }

    pub(crate) fn transition_view(&mut self, action: Action) -> Damage {
        use Damage::{None as Clean, Targets};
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
                if self.presentation.lifecycle.surface == surface {
                    return Clean;
                }
                self.presentation.lifecycle.surface = surface;
                Targets
            }
            Action::Authorize(scope) => {
                self.presentation.lifecycle.scope = scope;
                Clean
            }
            Action::Geometry => {
                // Coordinates are obsolete, but row identities remain valid
                // until the next layout commits a different viewport.
                self.presentation.pending = Targets;
                return Targets;
            }
            Action::Input => Targets,
            Action::LaidOut => {
                self.presentation.pending = Clean;
                if self.presentation.rows.as_ref() == self.visible_rows {
                    return Clean;
                }
                self.presentation.rows = Arc::from(self.visible_rows.as_slice());
                Clean
            }
        };
        self.publish(damage)
    }

    pub(crate) fn repaint(&mut self) {
        self.presentation.pending = self.presentation.pending.max(Damage::Paint);
    }

    pub(crate) fn poll_updates(&mut self) -> Damage {
        use Damage::{None as Clean, Paint, Targets};

        let mut damage = Clean;
        let mut changed = false;
        let now = std::time::Instant::now();
        let battery =
            (self.browser.is_some() || self.preferences.info.is_some()) && self.power.update(now);
        let minute = self.clock.take_if(|due| now >= *due).is_some();
        if self.poll_levels(now) || battery || minute {
            damage = Paint;
        }
        let artwork = self.artwork_visible();
        if let Some(browser) = &mut self.browser {
            let queued = matches!(browser.listing(), Listing::Queued);
            browser.drain_updates(|browser, update| {
                let next = match update {
                    Update::Listing => {
                        if let Some(actions) = &self.actions
                            && actions.target.as_deref() != super::action_target(browser)
                        {
                            self.actions = None;
                        }
                        Targets
                    }
                    Update::Rows | Update::Notice => Paint,
                    Update::Artwork if artwork => Paint,
                    Update::Metadata => {
                        // Evict offscreen misses too, before the next reply
                        // replaces the list of paths.
                        let paths = browser.metadata_changes();
                        if let Some(theme) = &mut self.theme {
                            theme.metadata_changed(paths);
                        }
                        if self.presentation.lifecycle.visible()
                            && metadata_visible(browser, &self.visible_rows, paths)
                        {
                            Paint
                        } else {
                            Clean
                        }
                    }
                    _ => Clean,
                };
                changed |= next != Clean
                    && matches!(update, Update::Listing | Update::Rows | Update::Metadata);
                damage = damage.max(next);
            });
            // Starting a read may unblock demand without producing a reply.
            changed |= queued != matches!(browser.listing(), Listing::Queued);
        }
        if self
            .theme
            .as_mut()
            .is_some_and(super::theme::Runtime::update)
        {
            damage = damage.max(Paint);
        }
        if changed {
            self.presentation.rows_version = self.presentation.rows_version.wrapping_add(1);
            self.publish(damage)
        } else {
            // Clocks, animations and artwork need paint, not new demand.
            self.presentation.pending = self.presentation.pending.max(damage);
            damage
        }
    }

    pub(super) fn present_library(&mut self) {
        if self.presentation.lifecycle.surface != Surface::Library {
            self.transition_view(Action::Surface(Surface::Library));
        } else if self.damage() == Damage::Targets && self.presentation.rows.is_empty() {
            // Standalone menus can start with an already populated browser.
            self.publish(Damage::None);
        }
    }

    fn publish(&mut self, damage: Damage) -> Damage {
        use Damage::Targets;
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

    fn device_visible(&self) -> bool {
        self.presentation.lifecycle.visible()
            && self
                .picker
                .as_ref()
                .is_some_and(|picker| picker.showing_device())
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
        #[cfg(not(test))]
        let browser = self.browser.as_mut().unwrap();
        #[cfg(test)]
        let mut browser = OfflineRequests(&mut self.last_metadata);
        match scope {
            MetadataScope::Nearby => browser.request_nearby_metadata(visible),
            MetadataScope::Library => browser.request_library_metadata(visible, rows),
            MetadataScope::Local => unreachable!(),
        }
    }
}

// Record the actual Browser calls, including scope and viewport. Fixtures
// must never authorize a background worker to send filenames to a provider.
#[cfg(test)]
struct OfflineRequests<'a>(&'a mut Option<(MetadataScope, bool, Vec<usize>)>);

#[cfg(test)]
impl OfflineRequests<'_> {
    fn request_nearby_metadata(&mut self, visible: bool) {
        *self.0 = Some((MetadataScope::Nearby, visible, vec![]));
    }

    fn request_library_metadata(&mut self, visible: bool, rows: &[usize]) {
        *self.0 = Some((MetadataScope::Library, visible, rows.to_vec()));
    }
}

impl Default for Presentation {
    fn default() -> Self {
        let source: SharedSubjectMutRef<'static, Menu, Infallible> = Shared::subject_mut_ref();
        // Read controls on entry or foregrounding, not on every navigation
        // or battery event. A pending write already includes its readback.
        source
            .clone()
            .distinct_until_key_changed(|m| m.device_visible())
            .filter(|m| m.device_visible())
            .subscribe(|m| {
                for level in [
                    &mut m.preferences.brightness,
                    &mut m.preferences.speaker_volume,
                ]
                .into_iter()
                .flatten()
                {
                    level.refresh();
                }
            });
        // A tap can enter a child without first selecting its parent row.
        // Keep focus by action identity when capabilities or labels change.
        source
            .clone()
            .distinct_until_key_changed(|m| {
                let actions = m.actions.as_ref()?;
                let browser = m.browser.as_ref()?;
                let child = actions.panel.parent_row(browser);
                Some((
                    child,
                    browser.linked_selected(),
                    browser.favorite_selected(),
                    m.resolver.is_some(),
                ))
            })
            .subscribe(|m| {
                let (Some(actions), Some(browser)) = (&mut m.actions, &m.browser) else {
                    return;
                };
                let focus = actions.panel.parent_row(browser).or_else(|| {
                    actions
                        .cursor
                        .selected()
                        .and_then(|i| actions.rows.get(i))
                        .map(|r| r.2)
                });
                actions.rows = browser_view::action_rows(browser, m.play, m.resolver.is_some());
                actions.cursor.fit(actions.rows.len(), actions.rows.len());
                if let Some(index) = actions.rows.iter().position(|row| Some(row.2) == focus) {
                    actions.cursor.select(index);
                }
            });
        source
            .clone()
            .distinct_until_key_changed(|m| {
                m.picker.as_ref().and_then(super::appearance::Picker::panel)
            })
            .subscribe(|m| {
                if let Some(picker) = &mut m.picker {
                    picker.focus_choice(
                        &m.themes,
                        m.theme.as_ref().map(|theme| &theme.options),
                        &m.preferences,
                    );
                }
            });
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
            .distinct_until_key_changed(|m| {
                let game = m.presentation.lifecycle.surface == Surface::Game;
                (game, m.selection().filter(|_| game || m.artwork_visible()))
            })
            .subscribe(|m| {
                let show = m.artwork_visible();
                if let Some(browser) = &mut m.browser {
                    if m.presentation.lifecycle.surface == Surface::Game {
                        browser.park_artwork();
                    } else {
                        browser.artwork(show);
                    }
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
                .then(|| m.presentation.rows.clone())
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
            .distinct_until_key_changed(|m| {
                (m.presentation.lifecycle.visible()
                    && m.grid.is_some()
                    && m.overlay() == Overlay::None)
                    .then(|| m.presentation.rows.clone())
            })
            .subscribe(|m| {
                let visible = m.presentation.lifecycle.visible()
                    && m.grid.is_some()
                    && m.overlay() == Overlay::None;
                if let Some(browser) = &mut m.browser {
                    browser.request_root_counts(if visible { &m.presentation.rows } else { &[] });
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

#[cfg(test)]
mod tests {
    use super::*;
    use rxrust::Context;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[test]
    fn inline_theme_changes_publish_only_the_hidden_media_state() {
        use crate::menu::{Message, Movement};
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path().join("Themes/Test");
        std::fs::create_dir_all(&theme).unwrap();
        std::fs::write(theme.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
        std::fs::write(theme.join("theme.xml"), "<theme/>").unwrap();
        let mut menu = Menu::default();
        menu.load_optional_theme(&dir.path().join("Theme"));
        menu.apply(Message::Settings);
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        menu.presentation.source.clone().subscribe(move |m| {
            assert!(!m.artwork_visible());
            assert!(m.picker.is_some(), "theme previews must remain hidden");
            seen.fetch_add(1, Relaxed);
        });
        for i in 1..=4 {
            assert!(menu.navigate(Movement::Right, false));
            assert_eq!(menu.theme.is_some(), i % 2 == 1);
            assert_eq!(calls.load(Relaxed), i);
        }
    }

    #[test]
    fn idle_turns_and_repeated_layouts_do_not_publish() {
        let mut menu = Menu::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        menu.presentation.source.clone().subscribe(move |_| {
            seen.fetch_add(1, Relaxed);
        });
        menu.visible_rows = vec![3, 4];
        menu.transition_view(Action::LaidOut);
        assert_eq!(calls.load(Relaxed), 1);
        for _ in 0..100 {
            assert!(!menu.update());
            menu.transition_view(Action::LaidOut);
        }
        assert_eq!(calls.load(Relaxed), 1);
        menu.visible_rows.reverse();
        menu.transition_view(Action::LaidOut);
        assert_eq!(calls.load(Relaxed), 2);
    }

    #[test]
    fn replacement_drops_subscribers_and_starts_with_a_fixed_graph() {
        let mut menu = Menu::default();
        let count = menu.presentation.source.inner().subscriber_count();
        assert_ne!(count, 0);
        for _ in 0..32 {
            let token = Arc::new(());
            let weak = Arc::downgrade(&token);
            menu.presentation.source.clone().subscribe(move |_| {
                let _ = &token;
            });
            for _ in 0..10 {
                menu.set_active(false);
                menu.set_active(true);
            }
            assert!(weak.upgrade().is_some());
            assert_eq!(
                menu.presentation.source.inner().subscriber_count(),
                count + 1
            );
            menu.reopen("Next".into(), Menu::default);
            assert!(weak.upgrade().is_none());
            assert_eq!(menu.presentation.source.inner().subscriber_count(), count);
        }
    }
}
