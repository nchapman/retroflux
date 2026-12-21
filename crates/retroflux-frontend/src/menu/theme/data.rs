//! The only layer that knows Retroflux's library conventions. No filesystem
//! probes here: even the largest page only binds the visible range.
use std::borrow::Cow;
use std::path::{Path, PathBuf};

use retroflux_browser::{Browser, Entry, Listing, Location};
use retroflux_theme::Collection;

use super::super::browser_view::{entry_name, location_name};
use super::super::{Message, SYSTEMS, demo_name};

pub(super) enum Page<'a> {
    Library(&'a Browser, &'a [Entry]),
    Demo(Option<usize>, &'a std::collections::HashSet<(usize, usize)>),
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
        match self {
            Self::Library(browser, entries) => {
                let location = browser.system().or_else(|| match &entries[index] {
                    Entry::Folder(place) => Some(place),
                    Entry::Game(_) => None,
                });
                let name = location.map_or_else(|| entry_name(&entries[index]), location_name);
                let mut key = Key::new(name, self.systems());
                match location {
                    Some(Location::Recent | Location::Favorites) => {
                        key.collection = Collection::Auto
                    }
                    Some(Location::Playlist(_) | Location::Collections) => {
                        key.collection = Collection::Custom;
                        key.id = "custom-collections".into();
                    }
                    _ => (),
                }
                if !key.systems
                    && let Location::Folder(folder) = browser.location()
                {
                    key.sources = folder.sources.iter().map(|s| s.path.clone()).collect();
                }
                key
            }
            Self::Demo(system, _) => Key::new(SYSTEMS[system.unwrap_or(index)], self.systems()),
        }
    }

    pub fn name(&self, index: usize) -> Cow<'_, str> {
        match self {
            Self::Library(_, entries) => entry_name(&entries[index]).into(),
            Self::Demo(None, _) => SYSTEMS[index].into(),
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
                _ => None,
            },
            Self::Demo(Some(s), favorites) => Some(favorites.contains(&(*s, index))),
            _ => None,
        }
    }

    pub fn game(&self, index: usize) -> Option<&retroflux_browser::Game> {
        if let Self::Library(_, entries) = self
            && let Entry::Game(game) = &entries[index]
        {
            Some(game)
        } else {
            None
        }
    }

    pub fn binding<'b>(&'b self, key: &'b Key, index: usize, field: &str) -> Option<Cow<'b, str>> {
        let game = self.game(index);
        Some(match field {
            "name" => self.name(index),
            "systemName" | "sourceSystemName" => key.id.as_str().into(),
            "systemFullname" => key.name.as_str().into(),
            "sourceSystemFullname" => match self {
                Self::Library(browser, _) => browser.system_label(game?).into(),
                _ => key.name.as_str().into(),
            },
            "filename" => game?.path.file_name()?.to_string_lossy(),
            "altemulator" => game?.emulator.as_deref()?.into(),
            "favorite" => if self.favorite(index)? { "Yes" } else { "No" }.into(),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub id: String,
    pub name: String,
    pub systems: bool,
    pub collection: Collection,
    pub sources: Vec<PathBuf>,
}

impl Key {
    fn new(name: &str, systems: bool) -> Self {
        // Keep exact ES-DE folder IDs usable, while recognizing common
        // Retroflux display labels. Never use a core hint as a system ID.
        let compact: String = name
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect();
        let id = match compact.as_str() {
            "gameboy" | "nintendogameboy" => "gb",
            "gameboyadvance" | "nintendogameboyadvance" => "gba",
            "gameboycolor" | "nintendogameboycolor" => "gbc",
            "nintendo" | "nintendoentertainmentsystem" => "nes",
            "supernintendo" | "supernintendoentertainmentsystem" => "snes",
            "nintendo64" => "n64",
            "nintendods" => "nds",
            "gamecube" | "nintendogamecube" => "gc",
            "segagenesis" => "genesis",
            "segamegadrive" | "md" => "megadrive",
            "segamastersystem" | "sms" => "mastersystem",
            "segagamegear" | "gg" => "gamegear",
            "playstation" | "sonyplaystation" | "ps1" => "psx",
            "playstation2" => "ps2",
            "turbografx-16" | "turbografx16" => "tg16",
            "wonderswan" => "wonderswan",
            "recentlyplayed" => "auto-lastplayed",
            "favorites" => "auto-favorites",
            "" => "_default",
            other => other,
        };
        Self {
            id: id.into(),
            name: name.into(),
            systems,
            collection: Collection::None,
            sources: vec![],
        }
    }
}

pub(super) const MEDIA: &[&str] = &[
    "cover",
    "backcover",
    "3dbox",
    "physicalmedia",
    "screenshot",
    "titlescreen",
    "marquee",
    "miximage",
    "fanart",
];

pub(super) fn media_path(game: &Path, kind: &str) -> Option<PathBuf> {
    if !MEDIA.contains(&kind) {
        return None;
    }
    let mut folder = game.parent()?.join(".res");
    if kind != "cover" {
        folder.push(kind);
    }
    let mut name = game.file_name()?.to_owned();
    name.push(".png");
    Some(folder.join(name))
}
