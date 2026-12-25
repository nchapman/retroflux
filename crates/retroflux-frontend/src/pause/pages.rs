//! Construct the menu from capabilities of this session, not emulator names.
use crate::Platform;
use retroflux_input::Button;
use retroflux_video::Scale;

use super::Action;
use crate::settings::{CoreOption, DiscStatus, Edit, Field, SHORTCUTS, Snapshot, button_name};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Page {
    Pause,
    Frontend,
    Emulator,
    Category(String),
    Controls,
    Shortcuts,
    Save,
}

pub(super) const TABS: [(&str, Page); 5] = [
    ("Frontend", Page::Frontend),
    ("Emulator", Page::Emulator),
    ("Controls", Page::Controls),
    ("Shortcuts", Page::Shortcuts),
    ("Save", Page::Save),
];

pub(super) struct Choice {
    pub field: Field,
    pub values: Vec<(String, String)>,
    pub current: usize,
    pub reset: String,
}

impl Choice {
    pub fn set(&self, i: usize) -> Action {
        Action::Edit(Edit::Set(self.field.clone(), self.values[i].0.clone()))
    }
}

pub(super) enum Target {
    Open(Page),
    Run(Action),
    Choose(Choice),
    Player,
    Discs(DiscStatus),
    Empty,
}

pub(super) struct Row {
    pub label: String,
    pub help: String,
    pub value: String,
    pub target: Target,
}

impl Row {
    fn new(label: &str, help: &str, target: Target) -> Self {
        Self {
            label: label.into(),
            help: help.split_whitespace().collect::<Vec<_>>().join(" "),
            value: String::new(),
            target,
        }
    }

    fn open(label: &str, help: &str, page: Page) -> Self {
        Self::new(label, help, Target::Open(page))
    }

    fn run(label: &str, help: &str, action: Action) -> Self {
        Self::new(label, help, Target::Run(action))
    }

    fn choice(
        label: &str,
        help: &str,
        field: Field,
        current: &str,
        reset: &str,
        values: Vec<(String, String)>,
    ) -> Self {
        let index = values
            .iter()
            .position(|(v, _)| v == current)
            .unwrap_or_default();
        let Some((_, value)) = values.get(index) else {
            return Self::new(label, help, Target::Empty);
        };
        let value = value.clone();
        let mut row = Self::new(
            label,
            help,
            Target::Choose(Choice {
                field,
                values,
                current: index,
                reset: reset.into(),
            }),
        );
        row.value = value;
        row
    }

    fn toggle(
        label: &str,
        help: &str,
        field: Field,
        enabled: bool,
        labels: [&str; 2],
        default: bool,
    ) -> Self {
        Self::choice(
            label,
            help,
            field,
            &enabled.to_string(),
            &default.to_string(),
            vec![
                ("false".into(), labels[0].into()),
                ("true".into(), labels[1].into()),
            ],
        )
    }

    fn core(option: &CoreOption, grouped: bool) -> Self {
        let name = if grouped {
            option.description_categorized.as_ref()
        } else {
            None
        }
        .unwrap_or(&option.description);
        let info = if grouped {
            option.info_categorized.as_ref()
        } else {
            None
        }
        .or(option.info.as_ref());
        let values = option
            .values
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let label = option
                    .labels
                    .get(i)
                    .and_then(Option::as_ref)
                    .unwrap_or(value);
                (value.clone(), label.clone())
            })
            .collect();
        Self::choice(
            name,
            info.map_or("Some changes require restarting the game.", String::as_str),
            Field::Core(option.key.clone()),
            &option.value,
            &option.default,
            values,
        )
    }
}

const BINDING_HELP: &str = "Assign a button or clear it. Buttons already in use swap places.";

fn buttons(shortcut: bool) -> Vec<(String, String)> {
    std::iter::once(("None".into(), "None".into()))
        .chain(
            Button::ALL
                .into_iter()
                .filter(|button| !shortcut || !matches!(button, Button::Start | Button::Select))
                .map(|button| {
                    let name = button_name(Some(button));
                    let label = if shortcut {
                        format!("Select + {name}")
                    } else {
                        name.clone()
                    };
                    (name, label)
                }),
        )
        .collect()
}

pub(super) fn rows(
    page: &Page,
    settings: Option<&Snapshot>,
    player: usize,
    platform: Platform,
) -> Vec<Row> {
    use Page::*;
    if *page == Pause {
        let mut rows = vec![
            Row::run("Resume", "", Action::Resume),
            Row::run("Save State", "", Action::Save),
            Row::run("Load State", "", Action::Load),
        ];
        if settings.is_some() {
            rows.push(Row::open("Game Settings", "", Frontend));
        }
        rows.push(Row::run("Frame Advance", "", Action::Advance));
        rows.push(Row::run("Reset", "", Action::Reset));
        rows.push(Row::run("Quit Game", "", Action::Quit));
        return rows;
    }
    let Some(settings) = settings else {
        return vec![];
    };
    let front = &settings.front;
    match page {
        Frontend => {
            let scale = if front.video.scale == Scale::Integer {
                "Integer"
            } else {
                "Aspect"
            };
            let mut rows = vec![Row::choice(
                "Screen Scaling",
                "Integer uses whole pixels when the picture fits.",
                Field::Scale,
                scale,
                "Aspect",
                ["Aspect", "Integer"].map(|s| (s.into(), s.into())).into(),
            )];
            if platform != Platform::MiyooMini
                && let Some(enabled) = front.video.scanlines
            {
                rows.push(Row::toggle(
                    "Screen Effect",
                    "Add horizontal lines to the game image.",
                    Field::Effect,
                    enabled,
                    ["None", "Scanlines"],
                    false,
                ));
            }
            if let Some(enabled) = front.sound {
                rows.push(Row::toggle(
                    "Sound",
                    "Play game audio at the current volume.",
                    Field::Sound,
                    enabled,
                    ["Off", "On"],
                    true,
                ));
            }
            rows.push(Row::choice(
                "Fast Forward",
                "Limit playback speed while fast-forwarding.",
                Field::Fast,
                &front.fast.to_string(),
                "0",
                [("0", "Unlimited"), ("2", "2×"), ("4", "4×"), ("8", "8×")]
                    .map(|(v, l)| (v.into(), l.into()))
                    .into(),
            ));
            rows
        }
        Emulator => {
            let visible = || settings.options.iter().filter(|o| o.visible);
            let mut rows: Vec<_> = settings
                .categories
                .iter()
                .filter(|c| visible().any(|o| o.category.as_ref() == Some(&c.key)))
                .map(|c| {
                    Row::open(
                        &c.description,
                        c.info.as_deref().unwrap_or_default(),
                        Category(c.key.clone()),
                    )
                })
                .collect();
            rows.extend(
                visible()
                    .filter(|o| {
                        !settings
                            .categories
                            .iter()
                            .any(|c| Some(&c.key) == o.category.as_ref())
                    })
                    .map(|o| Row::core(o, false)),
            );
            if let Some(status @ DiscStatus { current, count }) = settings.disc_picker() {
                let mut disc = Row::new(
                    "Disc",
                    "Insert a disc for this session.",
                    Target::Discs(status),
                );
                disc.value = match current {
                    Some(index) => format!("{} of {count}", index + 1),
                    None => format!("None of {count}"),
                };
                rows.push(disc);
            }
            if rows.is_empty() {
                rows.push(Row::new(
                    "No options",
                    "This emulator has no visible settings.",
                    Target::Empty,
                ));
            }
            rows
        }
        Category(key) => settings
            .options
            .iter()
            .filter(|o| o.visible && o.category.as_ref() == Some(key))
            .map(|o| Row::core(o, true))
            .collect(),
        Controls => {
            let mut port = Row::new("Player", "", Target::Player);
            port.value = (player + 1).to_string();
            let mut rows = vec![port];
            // RetroArch 69a4f0ea menu/menu_displaylist.c:6193-6232 uses port
            // descriptors for remaps. Keep unlisted targets accessible too:
            // external cores can provide partial labels. GBA marks X/Y unused.
            let mut other = Vec::new();
            use Button::*;
            for target in [
                Up, Down, Left, Right, A, B, X, Y, L, R, L2, R2, L3, R3, Start, Select,
            ] {
                let label = button_name(Some(target));
                let description = settings
                    .descriptors
                    .iter()
                    .find(|d| {
                        d.port == player as u32
                            && d.device == 1
                            && d.index == 0
                            && d.id == target as u32
                    })
                    .map(|d| d.description.trim())
                    .filter(|desc| !desc.is_empty());
                let name = match description {
                    Some(desc) if desc != label => format!("{label} · {desc}"),
                    _ => label,
                };
                let row = Row::choice(
                    &format!("Button {name}"),
                    BINDING_HELP,
                    Field::Pad(player, target),
                    &button_name(front.pads[player][target as usize]),
                    "None",
                    buttons(false),
                );
                if matches!(description, None | Some("Unused")) {
                    other.push(row);
                } else {
                    rows.push(row);
                }
            }
            rows.extend(other);
            rows.push(Row::choice(
                "Stick to D-pad",
                "Automatic unless the game reads a stick. Forced reserves the chosen stick.",
                Field::StickDpad(player),
                front.stick_mode(player),
                "Off",
                crate::settings::STICK_MODES
                    .map(|(_, label)| (label.into(), label.into()))
                    .into(),
            ));
            rows
        }
        Shortcuts => {
            let mut rows = vec![Row::toggle(
                "Open Menu",
                match platform {
                    Platform::Desktop => "Both stick clicks and F1 always work.",
                    Platform::Android => "Both stick clicks and Android Back always work.",
                    Platform::TrimuiBrick | Platform::Rg40xxV | Platform::MiyooMini => {
                        "The Menu button always works."
                    }
                },
                Field::Menu,
                front.shortcuts.start_select,
                ["L3 + R3", "Start + Select"],
                false,
            )];
            for (index, (name, _)) in SHORTCUTS.iter().enumerate() {
                rows.push(Row::choice(
                    name,
                    BINDING_HELP,
                    Field::Shortcut(index),
                    &button_name(front.shortcuts.buttons[index]),
                    "None",
                    buttons(true),
                ));
            }
            rows
        }
        Save => {
            let mut rows = Vec::new();
            if settings.game {
                rows.push(Row::run(
                    "Save for Game",
                    "",
                    Action::Edit(Edit::Save { game: true }),
                ));
            }
            rows.push(Row::run(
                "Save for System",
                "",
                Action::Edit(Edit::Save { game: false }),
            ));
            rows.push(Row::run(
                "Restore Defaults",
                "",
                Action::Edit(Edit::Restore),
            ));
            rows
        }
        Pause => unreachable!(),
    }
}
