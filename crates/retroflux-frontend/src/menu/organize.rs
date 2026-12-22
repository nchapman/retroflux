//! Controller-only choices for the current listing. No host text input is
//! needed; use shoulder paging to get around the character list quickly.
use super::*;
use retroflux_browser::Arrange;

const CHOICES: &[Arrange] = &[
    Arrange::Default,
    Arrange::Search(String::new()),
    Arrange::FavoritesFirst,
    Arrange::RecentlyPlayed,
    Arrange::MostPlayed,
    Arrange::PlayTime,
    Arrange::Rating,
    Arrange::Unplayed,
    Arrange::Completed,
];
const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

#[derive(Default)]
pub(super) struct Organizer {
    pub cursor: ListState,
    query: Option<String>,
}

impl Organizer {
    pub fn choose(&mut self, index: usize) -> Option<Arrange> {
        if let Some(query) = &mut self.query {
            match index {
                0 if query.is_empty() => return Some(Arrange::Default),
                0 => return Some(Arrange::Search(query.clone())),
                1 => {
                    query.pop();
                }
                2 if query.len() < 64 => query.push(' '),
                3.. if query.len() < 64 => query.push(char::from(*LETTERS.get(index - 3)?)),
                _ => (),
            }
            return None;
        }
        match CHOICES.get(index)? {
            Arrange::Search(_) => {
                self.query = Some(String::new());
                self.cursor = ListState::new(3);
                None
            }
            mode => Some(mode.clone()),
        }
    }

    pub fn back(&mut self) -> bool {
        if self.query.take().is_some() {
            self.cursor = ListState::new(1);
            return true;
        }
        false
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        current: &Arrange,
        header: Header<'_>,
    ) {
        if let Some(query) = &self.query {
            screen.header(Header {
                title: &format!("{query}_"),
                context: "Search titles",
                icon: Icon::Search,
                ..header
            });
            screen.footer("Choose letters, then Show results.", controls("Select"));
            screen.list(&mut self.cursor, LETTERS.len() + 3, |i| {
                let label = match i {
                    0 => "Show results",
                    1 => "Delete letter",
                    2 => "Space",
                    _ => std::str::from_utf8(&LETTERS[i - 3..i - 2]).unwrap(),
                };
                CleanRow::new(label, Message::Arrange(i))
            });
        } else {
            screen.header(Header {
                title: "Sort & filter",
                context: "Game Actions",
                icon: Icon::Sliders,
                ..header
            });
            screen.footer("Back clears an applied sort or filter.", controls("Select"));
            screen.list(&mut self.cursor, CHOICES.len(), |i| {
                let mode = &CHOICES[i];
                let row = CleanRow::new(mode.label(), Message::Arrange(i));
                if matches!(mode, Arrange::Search(_)) {
                    let trailing = if let Arrange::Search(term) = current {
                        Trailing::Value(term.as_str().into())
                    } else {
                        Trailing::Chevron
                    };
                    row.icon(Icon::Search).trailing(trailing)
                } else {
                    row.trailing(checked(current == mode))
                }
            });
        }
    }
}
