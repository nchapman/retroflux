//! Like RetroArch 69a4f0e menu_cbs_ok.c, keep entry and collection defaults
//! separate. Here the resolver owns both the allowed IDs and their persistence.
use super::{
    CleanRow, Icon, ListState, Message, Movement, Screen, appearance, checked, swipe_list,
};
use crate::emulators::Resolver;
use retroflux_browser::{Browser, Entry, Listing, Location};
use retroflux_library::Game;
use retroflux_ui::clean::PanelRow;

pub(super) struct Panel {
    game: Game,
    choices: Result<Vec<String>, String>,
    saved: [Result<Option<String>, String>; 2],
    resolved: Result<String, String>,
    cursor: ListState,
    page: Page,
}

enum Page {
    Overview,
    Status,
    Choose { system: bool, cursor: ListState },
}

impl Panel {
    pub fn open(browser: &Browser, resolver: &Resolver) -> Option<Self> {
        let Listing::Ready(entries) = browser.listing() else {
            return None;
        };
        let game = match entries.get(browser.index())? {
            Entry::Game(game) => game,
            Entry::Folder(Location::Folder(folder)) => folder.linked_game.as_deref()?,
            _ => return None,
        };
        Some(Self::load(game, resolver))
    }

    // Snapshot on entry and after a write, never during animated redraws.
    fn load(game: &Game, resolver: &Resolver) -> Self {
        let choices = resolver.choices(game);
        let resolved = resolver.resolve(game).map(|core| {
            let stem = core
                .path()
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy();
            let name = stem.strip_suffix("_libretro").unwrap_or(&stem);
            // Some packages prefix the library filename, not the chooser ID.
            if let Ok(ids) = &choices
                && !ids.iter().any(|id| id == name)
                && let Some(id) = name.strip_prefix("lib")
                && ids.iter().any(|candidate| candidate == id)
            {
                return id.to_owned();
            }
            name.to_owned()
        });
        Self {
            game: game.clone(),
            choices,
            saved: [false, true].map(|system| resolver.choice(game, system)),
            resolved,
            cursor: ListState::default(),
            page: Page::Overview,
        }
    }

    pub fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        match &mut self.page {
            Page::Overview => movement.apply(&mut self.cursor, repeat),
            Page::Choose { cursor, .. } => movement.apply(cursor, repeat),
            Page::Status => false,
        }
    }

    pub fn swipe(&mut self, forward: bool) -> bool {
        if let Page::Choose { cursor, .. } = &mut self.page
            && let Ok(ids) = &self.choices
        {
            return swipe_list(cursor, ids.len() + 1, forward);
        }
        false
    }

    pub fn back(&mut self) -> bool {
        let nested = !matches!(self.page, Page::Overview);
        self.page = Page::Overview;
        nested
    }

    pub fn apply(&mut self, message: Message, resolver: &Resolver) -> Result<(), String> {
        match (&self.page, message) {
            (Page::Overview, Message::EmulatorStatus) => {
                self.cursor.select(2);
                self.page = Page::Status;
            }
            (Page::Overview, Message::EmulatorScope(system)) => {
                self.cursor.select(usize::from(system));
                let ids = self.choices.as_ref().map_err(Clone::clone)?;
                let saved = self.saved[usize::from(system)]
                    .as_ref()
                    .map_err(Clone::clone)?;
                if ids.is_empty() && saved.is_none() {
                    self.page = Page::Status;
                } else {
                    let selected = ids.iter().position(|id| Some(id) == saved.as_ref());
                    self.page = Page::Choose {
                        system,
                        cursor: ListState::new(selected.map_or(0, |i| i + 1)),
                    };
                }
            }
            (Page::Choose { system, .. }, Message::EmulatorChoice(index)) => {
                let ids = self.choices.as_ref().map_err(Clone::clone)?;
                if index > ids.len() {
                    return Ok(());
                }
                let id = index.checked_sub(1).map(|i| ids[i].as_str());
                resolver.choose(&self.game, *system, id)?;
                let focus = usize::from(*system);
                *self = Self::load(&self.game, resolver);
                self.cursor = ListState::new(focus);
            }
            _ => (),
        }
        Ok(())
    }

    pub fn draw(&mut self, screen: &mut Screen<'_, Message>) {
        let empty = matches!(&self.choices, Ok(ids) if ids.is_empty());
        match &mut self.page {
            Page::Overview => {
                let [game, system] = self.saved.each_ref().map(|saved| match saved {
                    Ok(Some(id)) => id.as_str(),
                    Ok(None) => "Default",
                    Err(_) => "Unavailable",
                });
                let status = match &self.resolved {
                    Ok(id) if matches!(self.saved, [Ok(None), Ok(None)]) => {
                        format!("Automatic: {id}")
                    }
                    Ok(id) => format!("Current: {id}"),
                    Err(error) => error.clone(),
                };
                let rows = [
                    (format!("This game: {game}"), Message::EmulatorScope(false)),
                    (format!("System: {system}"), Message::EmulatorScope(true)),
                    (status, Message::EmulatorStatus),
                ];
                screen.choice_panel(
                    &self.game.name,
                    "Emulator",
                    &mut self.cursor,
                    rows.iter().map(|(label, action)| PanelRow {
                        label,
                        action: *action,
                        icon: (*action == Message::EmulatorStatus).then_some(Icon::Info),
                        trailing: Some(Icon::Chevron),
                    }),
                    Message::Back,
                    Message::Confirm,
                );
            }
            Page::Status => {
                let summary = match &self.resolved {
                    Ok(id) => format!("Current: {id}"),
                    Err(_) if empty => "Install a compatible core".into(),
                    Err(_) => "Cannot launch this game".into(),
                };
                let note = match &self.resolved {
                    Err(message) => message.as_str(),
                    Ok(_) if empty => "No compatible cores available for manual selection.",
                    Ok(_) => {
                        "Game preferences take priority over system preferences. Choose Default to remove a preference."
                    }
                };
                screen.details_panel(
                    (&self.game.name, "Emulator"),
                    (Some(Icon::Info), &summary),
                    &[],
                    note,
                    Message::Back,
                    None,
                );
            }
            Page::Choose { system, cursor } => {
                let Ok(ids) = &self.choices else { return };
                let saved = self.saved[usize::from(*system)]
                    .as_ref()
                    .ok()
                    .and_then(|s| s.as_deref());
                let title = if *system {
                    &self.game.system.name
                } else {
                    "This game"
                };
                screen.picker(
                    title,
                    cursor,
                    ids.len() + 1,
                    |i| {
                        let id = i.checked_sub(1).map(|i| ids[i].as_str());
                        CleanRow::new(id.unwrap_or("Default"), Message::EmulatorChoice(i))
                            .trailing(checked(saved == id))
                    },
                    appearance::picker_controls(),
                );
            }
        }
    }
}
