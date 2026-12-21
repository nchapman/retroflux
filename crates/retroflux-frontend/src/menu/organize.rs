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
    query: Option<String>,
}

impl Organizer {
    pub fn choose(&mut self, index: usize, cursor: &mut ListState) -> Option<Arrange> {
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
                *cursor = ListState::new(3);
                None
            }
            mode => Some(mode.clone()),
        }
    }

    pub fn view<'a>(
        &'a self,
        cursor: &'a mut ListState,
        current: &'a Arrange,
        body: &mut Vec<View<'a>>,
    ) {
        if let Some(query) = &self.query {
            body.push(title("Search titles"));
            body.push(text(format!("{query}_"), 24.).padding_x(16.));
            body.push(menu_list(cursor, LETTERS.len() + 3, 42., |i, selected| {
                let label = match i {
                    0 => "Show results",
                    1 => "Delete letter",
                    2 => "Space",
                    _ => std::str::from_utf8(&LETTERS[i - 3..i - 2]).unwrap(),
                };
                item(label, selected, "").on_click(Message::Arrange(i))
            }));
        } else {
            body.push(title("Sort & filter"));
            body.push(menu_list(cursor, CHOICES.len(), 44., move |i, selected| {
                let mode = &CHOICES[i];
                let status = if mode.label() == current.label() {
                    "Current"
                } else {
                    ""
                };
                item(mode.label(), selected, status).on_click(Message::Arrange(i))
            }));
        }
    }
}
