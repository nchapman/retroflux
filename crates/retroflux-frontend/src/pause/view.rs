//! Clean presentation for the active pause panel or its value picker.
use super::{Action, Field, Hit, Key, Menu, Page, Picker, Preview, Row, TABS, Target};
use retroflux_ui::Viewport;
use retroflux_ui::clean::{Header, Hint, Icon, Row as CleanRow, Screen, Style, Trailing};

impl Row {
    fn clean(&self, index: usize, selected: bool) -> CleanRow<'_, Hit> {
        let row = CleanRow::new(self.label.as_str(), Hit::Row(index));
        match &self.target {
            Target::Run(Action::Resume) => row.icon(Icon::Play),
            Target::Run(Action::Save) => row.icon(Icon::Save),
            Target::Run(Action::Load) => row.icon(Icon::Load),
            Target::Run(Action::Undo) => row.icon(Icon::Back),
            Target::Run(Action::Reset) => row.icon(Icon::Reset),
            Target::Run(Action::Quit) => row.icon(Icon::Quit),
            Target::Open(Page::Frontend) => row.icon(Icon::Settings).trailing(Trailing::Chevron),
            Target::Open(_) if selected => row.trailing(Trailing::Chevron),
            Target::Empty if !self.value.is_empty() => {
                row.trailing(Trailing::Value(self.value.as_str().into()))
            }
            Target::Choose(c) if c.field == Field::Sound => {
                row.trailing(Trailing::Switch(c.current == 1))
            }
            Target::Choose(_) | Target::Player | Target::Discs(_) => {
                let value = self.value.as_str();
                let trailing = match &self.target {
                    Target::Choose(c)
                        if matches!(c.field, Field::Pad(..) | Field::Shortcut(_))
                            && value != "None" =>
                    {
                        let (first, second) = value
                            .split_once(" + ")
                            .map_or((value, None), |(a, b)| (a, Some(b)));
                        Trailing::Binding(first, second)
                    }
                    _ => Trailing::Value(value.into()),
                };
                let row = if matches!(self.target, Target::Discs(_)) {
                    row.icon(Icon::Disc)
                } else {
                    row
                };
                row.trailing(trailing)
                    .steps(Hit::Step(index, Key::Left), Hit::Step(index, Key::Right))
            }
            _ => row,
        }
    }
}

impl<'a> Picker<'a> {
    fn clean(self, index: usize) -> CleanRow<'a, Hit> {
        let hit = Hit::Row(index);
        let row = match self {
            Self::Values(c) => CleanRow::new(c.values[index].1.as_str(), hit),
            Self::Discs(_) => CleanRow::new(format!("Disc {}", index + 1), hit).icon(Icon::Disc),
            Self::Players(_) => CleanRow::new((index + 1).to_string(), hit),
        };
        if self.current() == Some(index) {
            row.trailing(Trailing::Check)
        } else {
            row
        }
    }
}

fn hint(key: &'static str, label: &'static str, code: Key) -> Hint<'static, Hit> {
    Hint::new(key, label, Hit::Key(code))
}

impl Menu {
    pub(super) fn layout(&mut self, viewport: Viewport, status: Option<&str>) {
        let paused = self.panel.page == Page::Pause;
        let slot = self.selecting_slot();
        let tab = self.tab();
        let selected = self.panel.selected();
        let help = selected.map_or("", |row| row.help.as_str());
        let game = self.parents.first().unwrap_or(&self.panel);
        let style = if paused {
            Style::Pause
        } else {
            Style::Settings
        };
        let mut screen = Screen::with_accent(&mut self.ui, viewport, style, self.accent);
        let confirmation = self.confirming.as_ref().and_then(Action::confirmation);
        let toast = status.filter(|s| *s != "Paused" && confirmation.is_none());
        let clock = chrono::Local::now().format("%H:%M").to_string();
        screen.header(Header {
            title: &self.panel.name,
            context: if paused {
                self.system.as_deref().unwrap_or("Paused")
            } else {
                &game.name
            },
            icon: if paused {
                Icon::Controller
            } else {
                Icon::Cartridge
            },
            ..if toast.is_some() || self.warning.is_some() {
                Header::default()
            } else {
                crate::ui::status(self.battery, &clock)
            }
        });
        if let Some(tab) = tab {
            screen.tabs(&TABS.map(|(name, _)| name), tab, Hit::Tab);
        }
        let mut hints = Vec::new();
        let accept = match selected.map(|r| &r.target) {
            Some(Target::Choose(choice)) => {
                let binding = matches!(choice.field, Field::Pad(..) | Field::Shortcut(_));
                hints.push(hint(
                    "X",
                    if binding { "Clear" } else { "Default" },
                    Key::Clear,
                ));
                if binding { "Assign" } else { "Change" }
            }
            Some(Target::Player) => {
                hints.push(hint("X", "Default", Key::Clear));
                "Change"
            }
            Some(Target::Discs(_)) => "Change",
            _ => "Select",
        };
        hints.push(hint("B", "Back", Key::Back));
        if !matches!(selected.map(|r| &r.target), Some(Target::Empty)) {
            hints.push(hint("A", accept, Key::Accept));
        }
        screen.footer(help, hints);
        let rows = &self.panel.rows;
        let active = self.panel.cursor.selected().unwrap_or(0);
        screen.list(&mut self.panel.cursor, rows.len(), |i| {
            rows[i].clean(i, i == active)
        });
        if slot {
            let observed = &mut self.saved[self.slot.number as usize];
            match self.slot.preview {
                Preview::Image(..) | Preview::Legacy => *observed = true,
                Preview::Empty => *observed = false,
                Preview::Pending | Preview::Unavailable => (),
            }
            if self.requested_slot == Some(self.slot.number) {
                self.requested_slot = None;
            }
            let (image, caption) = match &self.slot.preview {
                _ if self.requested_slot.is_some() => (None, "…"),
                Preview::Image(w, h, pixels) => (Some((*w, *h, pixels.clone())), ""),
                Preview::Pending => (None, "…"),
                Preview::Empty => (None, "Empty slot"),
                Preview::Unavailable => (None, "Unavailable"),
                Preview::Legacy => (None, "No preview"),
            };
            screen.slots(
                self.requested_slot.unwrap_or(self.slot.number),
                image,
                caption,
                &self.saved,
                [Hit::Key(Key::Left), Hit::Key(Key::Right)],
                Hit::Slot,
            );
        }
        if let Some(cursor) = &mut self.picker {
            let row = self.panel.selected().unwrap();
            let picker = row.picker(self.player).unwrap();
            screen.picker(
                &row.label,
                cursor,
                picker.count(),
                |i| picker.clean(i),
                [
                    hint("B", "Cancel", Key::Back),
                    hint("A", "Apply", Key::Accept),
                ],
            );
        }
        if let Some(title) = confirmation {
            screen.confirm(title, "", Hit::Key(Key::Back), Hit::Key(Key::Accept));
        } else if let Some(text) = toast.filter(|_| self.warning.is_none()) {
            screen.toast(text, crate::ui::toast_icon(text));
        }
        let mut frame = screen.finish();
        if let Some(text) = &self.warning {
            // Use the wider non-interactive overlay even above a confirmation.
            let mut overlay =
                Screen::with_accent(&mut self.ui, viewport, Style::Overlay, self.accent);
            overlay.toast(text, Icon::Info);
            frame.overlay(overlay.finish());
        }
        self.frame = Some(frame);
    }
}
