//! Construct the menu from capabilities of this session, not emulator names.
use crate::{Capabilities, Undo};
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

fn grid_ratio(mut width: u32, mut height: u32) -> String {
    let (w, h) = (width, height);
    while height != 0 {
        (width, height) = (height, width % height);
    }
    format!("{}:{}", w / width, h / width)
}

fn display_ratio(aspect: f32) -> String {
    // Cores supply floats. Recover simple fractions without inventing long ratios.
    for denominator in 1..=64 {
        let numerator = (aspect * denominator as f32).round();
        if numerator > 0. && (aspect - numerator / denominator as f32).abs() < 0.0001 {
            return format!("{numerator}:{denominator}");
        }
    }
    format!("{aspect:.3}:1")
}

fn aspect_row(settings: &Snapshot) -> Row {
    const LABEL: &str = "Aspect Ratio";
    let locked = |value: &str, help: &str| {
        let mut row = Row::new(LABEL, help, Target::Empty);
        row.value = value.into();
        row
    };
    match settings.front.video.scale {
        Scale::Native | Scale::Integer => {
            return locked(
                "Pixel grid",
                "Native and Integer follow the pixels in each frame.",
            );
        }
        Scale::Fullscreen => {
            return locked("Screen", "Fullscreen stretches the picture to the screen.");
        }
        _ => (),
    }
    let Some(g) = settings.geometry.filter(|g| g.width > 0 && g.height > 0) else {
        return locked("Unavailable", "Waiting for the core's video geometry.");
    };
    let grid = grid_ratio(g.width, g.height);
    let base = g.width as f32 / g.height as f32;
    let core = g
        .aspect_ratio
        .filter(|a| a.is_finite() && *a > 0.)
        .unwrap_or(base);
    let ratio = if core == base {
        grid.clone()
    } else {
        display_ratio(core)
    };
    let core_label = format!("Core ({ratio})");
    if settings.front.video.scale == Scale::WholeRows {
        return locked(&core_label, "Legacy whole rows always use the core aspect.");
    }
    // Match Pastime 1350fa0's tolerance for nearly identical ratios.
    if (core - base).abs() < 0.005 {
        let ratio = if matches!(
            settings.front.video.scale,
            Scale::FitBase | Scale::CroppedBase
        ) {
            &grid
        } else {
            &ratio
        };
        return locked(ratio, "Core and base grid have the same aspect ratio.");
    }
    Row::choice(
        LABEL,
        "Use the core's intended shape or the proportions of its base grid.",
        Field::Aspect,
        settings.front.aspect(),
        "Core",
        vec![
            ("Core".into(), core_label),
            ("Base".into(), format!("Base grid ({grid})")),
        ],
    )
}

fn scaling_row(settings: &Snapshot) -> Row {
    let choices = crate::settings::SCALE_MODES
        .into_iter()
        .filter(|(mode, _, _)| {
            *mode != Scale::WholeRows || settings.front.video.scale == Scale::WholeRows
        })
        .map(|(_, value, label)| (value.into(), label.into()))
        .collect();
    let help = match settings.front.video.scale {
        Scale::Fit | Scale::FitBase => "Show the complete picture at the selected aspect ratio.",
        Scale::Native => "One screen pixel per game pixel. Uses Fit if too large.",
        Scale::Integer => "Use equal whole multiples on both axes. Uses Fit if too large.",
        Scale::Cropped | Scale::CroppedBase => {
            "Enlarge the picture. Edges and game text may be cut off."
        }
        Scale::Fullscreen => "Fill the screen, even if the picture stretches.",
        Scale::WholeRows => "Legacy scaling keeps whole rows, not square pixels.",
    };
    Row::choice(
        "Screen Scaling",
        help,
        Field::Scale,
        settings.front.scaling(),
        "Fit",
        choices,
    )
}

pub(super) fn rows(
    page: &Page,
    settings: Option<&Snapshot>,
    player: usize,
    capabilities: Capabilities,
    undo: Option<Undo>,
) -> Vec<Row> {
    use Page::*;
    if *page == Pause {
        let mut rows = vec![
            Row::run("Resume", "", Action::Resume),
            Row::run("Save State", "", Action::Save),
            Row::run("Load State", "", Action::Load),
        ];
        // Undoing can itself be undone, so this row stays under the cursor.
        if let Some(undo) = undo {
            let label = match undo {
                Undo::Save => "Undo Save State",
                Undo::Load => "Undo Load State",
            };
            rows.push(Row::run(label, "", Action::Undo));
        }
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
            let mut rows = vec![scaling_row(settings), aspect_row(settings)];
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
                capabilities.menu_hint,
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
