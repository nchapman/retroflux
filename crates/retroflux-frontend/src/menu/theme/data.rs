//! The only layer that knows Retroflux's library conventions. No filesystem
//! probes here: bind only visible entries, even on very large pages.
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use retroflux_browser::{Browser, Entry, Listing, Location};
use retroflux_library::{Media, Metadata, System};
use retroflux_theme::Collection;

use super::super::browser_view::{entry_name, location_name, rating};
use super::super::{Message, SYSTEMS, demo_name};

pub(super) enum Page<'a> {
    Library(&'a Browser, &'a [Entry]),
    Demo(Option<usize>, &'a HashSet<(usize, usize)>),
}

impl<'a> Page<'a> {
    pub fn library(browser: &'a Browser) -> Option<Self> {
        let Listing::Ready(entries) = browser.listing() else {
            return None;
        };
        (browser.details().is_none() && browser.notice().is_none() && !entries.is_empty())
            .then_some(Self::Library(browser, entries))
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Library(_, entries) => entries.len(),
            Self::Demo(None, _) => SYSTEMS.len(),
            Self::Demo(Some(_), _) => 10_000,
        }
    }

    pub fn systems(&self) -> bool {
        match self {
            Self::Library(browser, _) => browser.depth() == 0,
            Self::Demo(system, _) => system.is_none(),
        }
    }

    pub fn key(&self, index: usize) -> Key {
        let systems = self.systems();
        let (id, theme, name, collection) = match self {
            Self::Library(browser, entries) => {
                let location = if systems {
                    let Entry::Folder(place) = &entries[index] else {
                        unreachable!("library root contains only systems and shortcuts")
                    };
                    place
                } else {
                    browser.location()
                };
                let label = location_name(location);
                match location {
                    Location::Folder(folder) => {
                        let s = &folder.system;
                        (
                            s.id.as_str(),
                            s.theme.as_str(),
                            s.name.as_str(),
                            Collection::None,
                        )
                    }
                    Location::Recent => ("recent", "auto-lastplayed", label, Collection::Auto),
                    Location::Favorites => ("favorites", "auto-favorites", label, Collection::Auto),
                    Location::Collections | Location::Playlist(_) => (
                        "custom-collections",
                        "custom-collections",
                        label,
                        Collection::Custom,
                    ),
                    Location::Root => unreachable!(),
                }
            }
            Self::Demo(system, _) => {
                let (id, name) = SYSTEMS[system.unwrap_or(index)];
                (id, id, name, Collection::None)
            }
        };
        Key {
            id: id.into(),
            theme: theme.into(),
            name: name.into(),
            collection,
            systems,
        }
    }

    // Only on a scene cache miss. A collection can span several media roots;
    // ordinary folder navigation needs just one, regardless of library size.
    pub fn media_systems(&self) -> Vec<Arc<System>> {
        let Self::Library(browser, entries) = self else {
            return Vec::new();
        };
        if let Location::Folder(folder) = browser.location() {
            return vec![folder.system.clone()];
        }
        let mut seen = HashSet::new();
        entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Game(game) if seen.insert(&game.system.media) => Some(game.system.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn name(&self, index: usize) -> Cow<'_, str> {
        match self {
            Self::Library(_, entries) => entry_name(&entries[index]).into(),
            Self::Demo(None, _) => SYSTEMS[index].1.into(),
            Self::Demo(Some(_), _) => demo_name(index).into(),
        }
    }

    pub fn action(&self, index: usize) -> Message {
        match self {
            Self::Library(..) => Message::Browse(index),
            Self::Demo(None, _) => Message::Open(index),
            Self::Demo(Some(system), _) => Message::Favorite(*system, index),
        }
    }

    pub fn folder(&self, index: usize) -> bool {
        matches!(self, Self::Library(_, entries) if matches!(entries[index], Entry::Folder(_)))
    }

    pub fn favorite(&self, index: usize) -> Option<bool> {
        match self {
            Self::Library(browser, entries) => match &entries[index] {
                Entry::Game(game) => browser.is_favorite(game),
                Entry::Folder(Location::Folder(folder)) if !self.systems() => {
                    Some(folder.metadata.flag("favorite"))
                }
                _ => None,
            },
            Self::Demo(Some(s), favorites) => Some(favorites.contains(&(*s, index))),
            _ => None,
        }
    }

    pub fn media(&self, index: usize, kind: &str) -> Option<Media> {
        let Self::Library(_, entries) = self else {
            return None;
        };
        match &entries[index] {
            Entry::Game(game) => game.media(kind),
            Entry::Folder(Location::Folder(folder)) if !self.systems() => folder.media(kind),
            _ => None,
        }
    }

    fn source(&self, index: usize) -> Option<(&Path, &System, &Metadata)> {
        let Self::Library(_, entries) = self else {
            return None;
        };
        match &entries[index] {
            Entry::Game(g) => Some((&g.path, &g.system, &g.metadata)),
            Entry::Folder(Location::Folder(f)) => Some((&f.path, &f.system, &f.metadata)),
            _ => None,
        }
    }

    pub fn metadata(&self, index: usize) -> Option<&Metadata> {
        Some(self.source(index)?.2)
    }

    // ES-DE 0b2897d, GamelistView::updateView: collections keep the source
    // system separate from the active theme and display metadata.
    pub fn binding<'b>(&'b self, key: &'b Key, index: usize, field: &str) -> Option<Cow<'b, str>> {
        let source = self.source(index);
        let value = |name| source?.2.get(name).filter(|s| !s.is_empty());
        Some(match field {
            "name" => self.name(index),
            "systemName" => key.id.as_str().into(),
            "systemFullname" => key.name.as_str().into(),
            "sourceSystemName" => source.map_or(&key.id, |(_, s, _)| &s.id).as_str().into(),
            "sourceSystemFullname" => source
                .map_or(&key.name, |(_, s, _)| &s.name)
                .as_str()
                .into(),
            "customCollectionNameGrouped"
                if key.collection == Collection::Custom && self.folder(index) =>
            {
                self.name(index)
            }
            "customCollectionNameGames"
                if key.collection == Collection::Custom && !self.folder(index) =>
            {
                key.name.as_str().into()
            }
            "physicalName" => source?.0.file_stem()?.to_string_lossy(),
            "filename" | "physicalNameExtension" => source?.0.file_name()?.to_string_lossy(),
            "favorite" => yes_no(self.favorite(index)?).into(),
            "completed" | "kidgame" | "broken" => yes_no(source?.2.flag(field)).into(),
            "description" => value("desc")?.into(),
            "emulator" => value("altemulator")?.into(),
            "rating" => rating(source?.2).to_string().into(),
            "playtime" => playtime(value(field)?.parse().ok()?).into(),
            _ => value(field)?.into(),
        })
    }
}

fn yes_no(flag: bool) -> &'static str {
    if flag { "yes" } else { "no" }
}

// ES-DE 0b2897d, FileData::getPlayTimeString.
fn playtime(seconds: u64) -> String {
    match seconds {
        0 => "unknown".into(),
        1..120 => "1 minute".into(),
        120..7200 => format!("{} minutes", seconds / 60),
        _ => format!("{} hours", (seconds / 360) as f64 / 10.),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub id: String,
    pub name: String,
    pub theme: String,
    pub systems: bool,
    pub collection: Collection,
}
