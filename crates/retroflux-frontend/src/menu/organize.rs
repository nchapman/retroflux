//! Controller-only sorting and title search. No host text input is needed.
use super::{Message, Movement};
use retroflux_browser::Arrange;
use retroflux_ui::clean::{Icon, PanelRow, Screen};
use retroflux_ui::{ListState, Navigation};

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
const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
// Preserve the existing Arrange messages while putting the editing keys last.
const SUBMIT: usize = 0;
const DELETE: usize = 1;
const SPACE: usize = 2;
const KEY_COUNT: usize = LETTERS.len() + 3;

fn key(index: usize) -> (&'static str, Message) {
    let (label, id) = match index {
        36 => ("Space", SPACE),
        37 => ("Delete", DELETE),
        38 => ("Search", SUBMIT),
        i => (&LETTERS[i..i + 1], i + 3),
    };
    (label, Message::Arrange(id))
}

#[derive(Debug, PartialEq)]
pub(super) enum Choice {
    Ignored,
    Edited,
    Apply(Arrange),
}

#[derive(Default)]
pub(super) struct Organizer {
    cursor: ListState,
    system: String,
    query: String,
    searching: bool,
}

fn active_choice(current: &Arrange) -> Option<usize> {
    CHOICES
        .iter()
        .position(|mode| std::mem::discriminant(mode) == std::mem::discriminant(current))
}

impl Organizer {
    pub fn new(system: &str, current: &Arrange) -> Self {
        let mut cursor = ListState::new(active_choice(current).unwrap_or_default());
        cursor.fit(CHOICES.len(), CHOICES.len());
        Self {
            cursor,
            system: system.into(),
            query: match current {
                Arrange::Search(term) => term.clone(),
                _ => String::new(),
            },
            searching: false,
        }
    }

    pub fn searching(&self) -> bool {
        self.searching
    }

    pub fn choose(&mut self, index: usize) -> Choice {
        if self.searching {
            let length = self.query.len();
            let cell = match index {
                SUBMIT if self.query.is_empty() => return Choice::Apply(Arrange::Default),
                SUBMIT => return Choice::Apply(Arrange::Search(self.query.clone())),
                DELETE => {
                    self.query.pop();
                    37
                }
                SPACE => {
                    if self.query.len() < 64 {
                        self.query.push(' ');
                    }
                    36
                }
                _ => {
                    let Some(&letter) = LETTERS.as_bytes().get(index - 3) else {
                        return Choice::Ignored;
                    };
                    if self.query.len() < 64 {
                        self.query.push(char::from(letter));
                    }
                    index - 3
                }
            };
            if self.query.len() == length && self.cursor.selected() == Some(cell) {
                return Choice::Ignored;
            }
            self.cursor.select(cell);
            return Choice::Edited;
        }
        match CHOICES.get(index) {
            Some(Arrange::Search(_)) => {
                self.searching = true;
                self.cursor.fit(KEY_COUNT, KEY_COUNT);
                self.cursor.select(0);
                Choice::Edited
            }
            Some(mode) => Choice::Apply(mode.clone()),
            None => Choice::Ignored,
        }
    }

    pub fn back(&mut self, current: &Arrange) -> bool {
        if !self.searching {
            return false;
        }
        self.searching = false;
        match current {
            Arrange::Search(term) => self.query.clone_from(term),
            _ => self.query.clear(),
        }
        self.cursor.fit(CHOICES.len(), CHOICES.len());
        self.cursor.select(1);
        true
    }

    pub fn navigate(&mut self, movement: Movement, repeat: bool) -> bool {
        use Movement::{Left, List, NextGroup, PreviousGroup, Right};
        use Navigation::{Down, First, Last, PageDown, PageUp};
        let Some(index) = self.cursor.selected() else {
            return false;
        };
        // A fresh press wraps, while a held direction stops at the edge.
        let step = |pos: usize, count: usize, distance: usize| {
            let forward = matches!(movement, Right | NextGroup | List(Down | PageDown));
            match (forward, repeat) {
                (true, true) => (pos + distance).min(count - 1),
                (false, true) => pos.saturating_sub(distance),
                (true, false) => (pos + distance) % count,
                (false, false) => (pos + count - distance) % count,
            }
        };
        let next = match movement {
            List(First | Last) => return movement.apply(&mut self.cursor, repeat),
            List(Navigation::Up | Down) if !self.searching => {
                return movement.apply(&mut self.cursor, repeat);
            }
            _ if !self.searching => {
                let distance = match movement {
                    PreviousGroup | NextGroup | List(PageUp | PageDown) => {
                        CHOICES.len().div_ceil(2)
                    }
                    _ => 1,
                };
                step(index, CHOICES.len(), distance)
            }
            Left | Right => {
                let width = if index < 36 { 9 } else { 3 };
                index / 9 * 9 + step(index % 9, width, 1)
            }
            _ => {
                let row = index / 9;
                let col = index % 9;
                let next_row = step(row, 5, 1);
                // Each editing key occupies three columns. Leave it through
                // the center column and enter it through any of the three.
                let x = if row == 4 { 3 * col + 1 } else { col };
                next_row * 9 + if next_row == 4 { x / 3 } else { x }
            }
        };
        self.cursor.select(next);
        next != index
    }

    pub fn draw(&mut self, screen: &mut Screen<'_, Message>, current: &Arrange) {
        let context = if self.system.is_empty() {
            "Library".to_owned()
        } else {
            format!("{} · Library", self.system)
        };
        if self.searching {
            screen.keyboard_panel(
                &context,
                &self.query,
                &mut self.cursor,
                std::array::from_fn(key),
                Message::Back,
                Message::Confirm,
            );
        } else {
            let active = active_choice(current);
            let rows = CHOICES.iter().enumerate().map(|(i, mode)| PanelRow {
                label: mode.label(),
                icon: None,
                trailing: if Some(i) == active {
                    Some(Icon::Check)
                } else if matches!(mode, Arrange::Search(_)) {
                    Some(Icon::Chevron)
                } else {
                    None
                },
                action: Message::Arrange(i),
            });
            screen.choice_panel(
                &context,
                "Sort & filter",
                &mut self.cursor,
                rows,
                Message::Back,
                Message::Confirm,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Movement::{Left, List, NextGroup, PreviousGroup, Right};
    use Navigation::{Down, Last, Up};
    use retroflux_ui::Viewport;
    use retroflux_ui::clean::{Style, ui};

    #[test]
    fn keyboard_wraps_rows_and_aligns_the_three_wide_keys() {
        let mut organizer = Organizer::default();
        organizer.choose(1);
        assert!(!organizer.navigate(Left, true));
        for (direction, expected) in [
            (Left, 8),
            (List(Up), 38),
            (Right, 36),
            (List(Down), 1),
            (NextGroup, 10),
            (List(Last), 38),
            (Left, 37),
            (PreviousGroup, 31),
        ] {
            assert!(organizer.navigate(direction, false));
            assert_eq!(organizer.cursor.selected(), Some(expected));
        }
        assert!(organizer.back(&Arrange::Default));
        assert_eq!(organizer.cursor.selected(), Some(1));
        assert!(organizer.navigate(NextGroup, false));
        assert_eq!(organizer.cursor.selected(), Some(6));
        assert!(!organizer.back(&Arrange::Default));
    }

    #[test]
    fn cancelling_a_search_discards_only_the_unsubmitted_edits() {
        let mut ui = ui();
        let view = Viewport::new(640, 480, 480., 1.).unwrap();
        for current in [Arrange::Default, Arrange::Search("A".into())] {
            let mut organizer = Organizer::new("", &current);
            for _ in 0..2 {
                let mut screen = Screen::new(&mut ui, view, Style::Library);
                organizer.draw(&mut screen, &current);
                organizer.choose(1);
                organizer.choose(4); // B
                assert!(organizer.back(&current));
            }
            organizer.choose(1);
            assert_eq!(organizer.choose(SUBMIT), Choice::Apply(current));
        }
    }

    #[test]
    fn active_search_reopens_for_editing_and_pointer_selection_tracks_the_key() {
        let mut organizer = Organizer::new("", &Arrange::Search("A".into()));
        let mut ui = ui();
        let view = Viewport::new(320, 240, 480., 1.).unwrap();
        let mut draw = |org: &mut Organizer| {
            let mut screen = Screen::new(&mut ui, view, Style::Library);
            org.draw(&mut screen, &Arrange::Search("A".to_owned()));
            screen.finish().confirm().copied()
        };
        assert_eq!(draw(&mut organizer), Some(Message::Arrange(1)));
        organizer.choose(1);
        assert_eq!(draw(&mut organizer), Some(Message::Arrange(3)));
        organizer.choose(SPACE);
        organizer.choose(38);
        assert_eq!(draw(&mut organizer), Some(Message::Arrange(38)));
        assert_eq!(
            organizer.choose(SUBMIT),
            Choice::Apply(Arrange::Search("A 9".to_owned()))
        );
        for _ in 0..4 {
            organizer.choose(DELETE);
        }
        assert_eq!(organizer.choose(SUBMIT), Choice::Apply(Arrange::Default));
        for _ in 0..65 {
            organizer.choose(4);
        }
        assert_eq!(
            organizer.choose(SUBMIT),
            Choice::Apply(Arrange::Search("B".repeat(64)))
        );
    }
}
