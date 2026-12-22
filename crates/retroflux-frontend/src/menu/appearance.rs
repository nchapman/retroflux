//! Stock settings lists, even when the selected theme cannot draw a browser.
//! ES-DE 0b2897d GuiMenu.cpp:230–523 filters selectable choices, localizes
//! labels and appends only the built-in transitions the theme hasn't hidden.
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use retroflux_theme::{Capabilities, Choice, Settings};
use retroflux_ui::{Color, ListState};

use super::{AppSetting, Library, Message, checked, controls};
use retroflux_ui::clean::{Header, Icon, MINT, Row as CleanRow, Screen, Trailing, Transition};

mod themes;
pub(super) use themes::Themes;

pub(super) struct Storage {
    base: PathBuf,
    library: PathBuf,
    data: PathBuf,
}

impl Storage {
    pub fn new(library: &Library, base: &Path) -> Self {
        let root = &library.root;
        Self {
            base: base.to_owned(),
            library: root.clone(),
            data: library
                .options
                .data_dir
                .clone()
                .unwrap_or_else(|| root.parent().unwrap_or(root).join("ES-DE")),
        }
    }

    // Match the browser's local history boundary; never store paths or raw
    // manifest strings. The host supplies trusted, stable directories.
    fn directory(&self) -> Option<PathBuf> {
        let dir = self.base.canonicalize().ok()?.join(".retroflux");
        if dir.starts_with(self.library.canonicalize().ok()?)
            || (self.data.try_exists().ok()? && dir.starts_with(self.data.canonicalize().ok()?))
            || (dir.try_exists().ok()? && !dir.symlink_metadata().ok()?.is_dir())
        {
            return None;
        }
        Some(dir)
    }

    fn file(&self, path: &Path) -> Option<PathBuf> {
        let dir = self.directory()?;
        let theme = path.canonicalize().ok()?;
        if dir.starts_with(&theme) {
            return None;
        }
        let id = blake3::hash(theme.as_os_str().as_encoded_bytes());
        Some(dir.join(format!("theme-{id}.txt")))
    }
}

fn read(file: &Path) -> Option<String> {
    if !file.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    fs::File::open(file)
        .ok()?
        .take(1025)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 1024).then_some(text)
}

fn save(
    file: &Path,
    values: impl IntoIterator<Item = (&'static str, blake3::Hash)>,
) -> io::Result<()> {
    let dir = file.parent().unwrap();
    fs::create_dir_all(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = fs::File::create_new(&temp)?;
    let result = (|| {
        for (title, hash) in values {
            writeln!(out, "{title}={hash}")?;
        }
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

struct Row {
    title: &'static str,
    field: Option<fn(&mut Settings) -> &mut String>,
    choices: Vec<Choice>,
    current: Option<usize>,
    saved: Option<blake3::Hash>,
}

fn simple(name: &str) -> Choice {
    Choice {
        name: name.into(),
        selectable: true,
        ..Choice::default()
    }
}

fn label<'a>(choice: &'a Choice, language: &str) -> &'a str {
    choice
        .labels
        .iter()
        .find(|(locale, _)| locale == language)
        .or_else(|| choice.labels.first())
        .map(|(_, label)| label.as_str())
        .unwrap_or(match choice.name.as_str() {
            "automatic" => "Automatic",
            "builtin-instant" => "Instant (built-in)",
            "builtin-slide" => "Slide (built-in)",
            "builtin-fade" => "Fade (built-in)",
            name => name,
        })
}

pub(super) struct Options {
    pub path: PathBuf,
    file: Option<PathBuf>,
    settings: Settings,
    rows: Vec<Row>,
}

fn preference(text: &str, title: &str) -> Option<blake3::Hash> {
    text.lines()
        .filter_map(|s| s.split_once('='))
        .find(|(key, _)| *key == title)
        .and_then(|(_, hash)| blake3::Hash::from_hex(hash).ok())
}

impl Options {
    pub fn enabled(&self, title: &str) -> bool {
        self.rows
            .iter()
            .any(|row| row.title == title && row.current == Some(0))
    }

    pub fn toggle(&mut self, index: usize, value: usize) -> bool {
        if self
            .rows
            .get(index)
            .is_some_and(|row| row.field.is_none() && value < row.choices.len())
        {
            self.commit(index, value, self.settings.clone());
            return true;
        }
        false
    }

    pub fn new(
        path: &Path,
        caps: &Capabilities,
        settings: &mut Settings,
        storage: Option<&Storage>,
    ) -> Self {
        let file = storage.and_then(|s| s.file(path));
        let text = file.as_deref().and_then(read).unwrap_or_default();
        let mut rows = Vec::new();
        let mut add = |title: &'static str,
                       field: fn(&mut Settings) -> &mut String,
                       mut choices: Vec<Choice>| {
            // A hidden first variant can still be the compiler's default.
            let default = choices.first().is_some_and(|c| c.selectable).then_some(0);
            choices.retain(|c| c.selectable);
            if choices.is_empty() {
                return;
            }
            let saved = preference(&text, title);
            let value = field(settings);
            // Explicit host settings override local preferences for this run.
            if value.is_empty()
                && let Some(hash) = saved
                && let Some(choice) = choices
                    .iter()
                    .find(|c| blake3::hash(c.name.as_bytes()) == hash)
            {
                value.clone_from(&choice.name);
            }
            let current = choices.iter().position(|c| c.name == *value).or(default);
            rows.push(Row {
                title,
                field: Some(field),
                choices,
                current,
                saved,
            });
        };
        let names = |list: &[String]| list.iter().map(|s| simple(s)).collect();
        add(
            "Variant",
            |s| &mut s.variant,
            caps.variants.iter().map(|v| v.choice.clone()).collect(),
        );
        add(
            "Color Scheme",
            |s| &mut s.color_scheme,
            caps.color_schemes.clone(),
        );
        add("Font Size", |s| &mut s.font_size, names(&caps.font_sizes));
        add(
            "Aspect Ratio",
            |s| &mut s.aspect_ratio,
            names(&caps.aspect_ratios),
        );
        let mut transitions = vec![simple("automatic")];
        transitions.extend(caps.transitions.iter().map(|p| p.choice.clone()));
        for name in ["builtin-instant", "builtin-slide", "builtin-fade"] {
            if !caps
                .suppressed_transition_profiles
                .iter()
                .any(|s| s == name)
            {
                transitions.push(simple(name));
            }
        }
        add("Transitions", |s| &mut s.transitions, transitions);
        add("Language", |s| &mut s.language, names(&caps.languages));
        for title in ["Video Previews", "Animations", "Navigation Sounds"] {
            if title == "Navigation Sounds" && !cfg!(feature = "theme-sounds") {
                continue;
            }
            let saved = preference(&text, title);
            rows.push(Row {
                title,
                field: None,
                choices: vec![simple("On"), simple("Off")],
                current: Some(usize::from(saved == Some(blake3::hash(b"Off")))),
                saved,
            });
        }
        Self {
            path: path.to_owned(),
            file,
            settings: settings.clone(),
            rows,
        }
    }

    pub fn selection(&self, index: usize, value: usize) -> Option<Settings> {
        let row = self.rows.get(index)?;
        let mut settings = self.settings.clone();
        (row.field?)(&mut settings).clone_from(&row.choices.get(value)?.name);
        Some(settings)
    }

    pub fn commit(&mut self, index: usize, value: usize, settings: Settings) {
        self.settings = settings;
        let row = &mut self.rows[index];
        row.current = Some(value);
        row.saved = Some(blake3::hash(row.choices[value].name.as_bytes()));
        if let Some(file) = &self.file
            && let Err(error) = save(
                file,
                self.rows
                    .iter()
                    .filter_map(|row| Some((row.title, row.saved?))),
            )
        {
            eprintln!("Could not save theme settings: {}", error.kind());
        }
    }
}

const ACCENTS: [(&str, Color); 6] = [
    ("Mint", MINT),
    ("Sky", Color::rgb(0x7d, 0xc9, 0xff)),
    ("Lilac", Color::rgb(0xc0, 0xa3, 0xff)),
    ("Pink", Color::rgb(0xff, 0x98, 0xc5)),
    ("Coral", Color::rgb(0xff, 0x96, 0x7e)),
    ("Gold", Color::rgb(0xff, 0xd5, 0x68)),
];

#[derive(Default)]
pub(super) struct Preferences {
    transition: usize,
    accent: usize,
}

impl Preferences {
    pub fn transition(&self) -> Transition {
        Transition::ALL[self.transition]
    }

    pub fn accent(&self) -> Color {
        ACCENTS[self.accent].1
    }

    fn current(&self, setting: AppSetting) -> usize {
        match setting {
            AppSetting::GameTransition => self.transition,
            AppSetting::AccentColor => self.accent,
        }
    }

    fn set(&mut self, setting: AppSetting, index: usize) {
        match setting {
            AppSetting::GameTransition => self.transition = index,
            AppSetting::AccentColor => self.accent = index,
        }
    }
}

impl AppSetting {
    const ALL: [Self; 2] = [Self::GameTransition, Self::AccentColor];

    fn title(self) -> &'static str {
        match self {
            Self::GameTransition => "Game Transition",
            Self::AccentColor => "Accent Color",
        }
    }

    fn count(self) -> usize {
        match self {
            Self::GameTransition => Transition::ALL.len(),
            Self::AccentColor => ACCENTS.len(),
        }
    }

    fn label(self, index: usize) -> &'static str {
        match self {
            Self::GameTransition => Transition::ALL[index].name(),
            Self::AccentColor => ACCENTS[index].0,
        }
    }
}

#[derive(Clone, Copy)]
enum Panel {
    Themes,
    ThemeOption(usize),
    App(AppSetting),
}

#[derive(Default)]
pub(super) struct Picker {
    root: ListState,
    panel: Option<(Panel, ListState)>,
}

// Append stock choices so manifest rows keep their positions and action indices.
fn app_start(themes: &Themes, options: Option<&Options>) -> usize {
    usize::from(themes.available()) + 1 + options.map_or(0, |o| o.rows.len())
}

impl Picker {
    pub fn open_themes(&mut self, current: Option<usize>) {
        self.root.select(0);
        self.panel = Some((Panel::Themes, ListState::new(current.unwrap_or_default())));
    }

    pub fn choosing_theme(&self) -> bool {
        matches!(self.panel, Some((Panel::Themes, _)))
    }

    // Boolean runtime settings apply directly; selectable manifest fields
    // always use a choice picker, even if the manifest has just two values.
    pub fn open(&mut self, index: usize, options: &Options, has_themes: bool) -> Option<usize> {
        let row = options.rows.get(index)?;
        self.root.select(index + 1 + usize::from(has_themes));
        if row.field.is_none() {
            return Some(usize::from(row.current == Some(0)));
        }
        self.panel = Some((
            Panel::ThemeOption(index),
            ListState::new(row.current.unwrap_or_default()),
        ));
        None
    }

    pub fn open_app(
        &mut self,
        setting: AppSetting,
        themes: &Themes,
        options: Option<&Options>,
        prefs: &Preferences,
    ) {
        let offset = AppSetting::ALL.iter().position(|&s| s == setting).unwrap();
        self.root.select(app_start(themes, options) + offset);
        self.panel = Some((Panel::App(setting), ListState::new(prefs.current(setting))));
    }

    pub fn apply_app(&mut self, prefs: &mut Preferences, index: usize) {
        if let Some((Panel::App(setting), _)) = self.panel
            && index < setting.count()
        {
            prefs.set(setting, index);
            self.back();
        }
    }

    pub fn step_app(
        &self,
        themes: &Themes,
        options: Option<&Options>,
        prefs: &mut Preferences,
        right: bool,
    ) -> bool {
        let Some(offset) = self
            .root
            .selected()
            .and_then(|i| i.checked_sub(app_start(themes, options)))
        else {
            return false;
        };
        let Some(&setting) = AppSetting::ALL.get(offset) else {
            return false;
        };
        let count = setting.count();
        let delta = if right { 1 } else { count - 1 };
        prefs.set(setting, (prefs.current(setting) + delta) % count);
        true
    }

    pub fn focus_size(&mut self, themes: &Themes) {
        self.root.select(usize::from(themes.available()));
    }

    pub fn at_root(&self) -> bool {
        self.panel.is_none()
    }

    pub fn step(&self, options: &Options, themes: &Themes, right: bool) -> Option<(usize, usize)> {
        let index = self
            .root
            .selected()?
            .checked_sub(1 + usize::from(themes.available()))?;
        let row = options.rows.get(index)?;
        let count = row.choices.len();
        let value = match row.current {
            Some(current) if right => (current + 1) % count,
            Some(current) => (current + count - 1) % count,
            None if right => 0,
            None => count - 1,
        };
        Some((index, value))
    }

    pub fn size_selected(&self, themes: &Themes) -> bool {
        self.root.selected() == Some(usize::from(themes.available()))
    }

    pub fn option(&self) -> Option<usize> {
        match self.panel {
            Some((Panel::ThemeOption(index), _)) => Some(index),
            _ => None,
        }
    }

    pub fn back(&mut self) -> bool {
        self.panel.take().is_some()
    }

    pub fn cursor(&mut self) -> &mut ListState {
        match &mut self.panel {
            Some((_, list)) => list,
            None => &mut self.root,
        }
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        themes: &Themes,
        options: Option<&Options>,
        percent: u16,
        prefs: &Preferences,
        header: Header<'_>,
    ) {
        let current = themes.current(options);
        let start = app_start(themes, options);
        let extra = usize::from(themes.available());
        let rows = options.map_or(&[][..], |o| o.rows.as_slice());
        let language = options.map_or("", |o| o.settings.language.as_str());
        screen.header(Header {
            title: "App Settings",
            context: "Retroflux",
            icon: Icon::Palette,
            ..header
        });
        screen.footer("", controls("Change"));
        screen.list(&mut self.root, start + AppSetting::ALL.len(), |i| {
            if i >= start {
                let setting = AppSetting::ALL[i - start];
                let row = CleanRow::new(setting.title(), Message::AppOption(setting)).trailing(
                    Trailing::Value(setting.label(prefs.current(setting)).into()),
                );
                let row = row.steps(Message::Step(i, false), Message::Step(i, true));
                return match setting {
                    AppSetting::AccentColor => row.swatch(prefs.accent()),
                    AppSetting::GameTransition => row,
                };
            }
            if i < extra {
                return CleanRow::new("Theme", Message::Themes)
                    .trailing(Trailing::Value(themes.label(current).into()));
            }
            if i == extra {
                return CleanRow::new("UI Size", Message::Sizes)
                    .steps(Message::Step(i, false), Message::Step(i, true))
                    .trailing(Trailing::Value(format!("{percent}%").into()));
            }
            let index = i - 1 - extra;
            let row = &rows[index];
            let trailing = if row.field.is_none() {
                Trailing::Switch(row.current == Some(0))
            } else {
                Trailing::Value(
                    row.current
                        .map_or("Default", |i| label(&row.choices[i], language))
                        .into(),
                )
            };
            let choice = CleanRow::new(row.title, Message::ThemeOption(index)).trailing(trailing);
            if row.field.is_some() {
                choice.steps(Message::Step(i, false), Message::Step(i, true))
            } else {
                choice
            }
        });

        let Some((panel, list)) = &mut self.panel else {
            return;
        };
        match *panel {
            Panel::Themes => screen.picker(
                "Theme",
                list,
                themes.len(),
                |i| {
                    CleanRow::new(themes.label(Some(i)), Message::SelectTheme(i))
                        .trailing(checked(current == Some(i)))
                },
                controls("Apply"),
            ),
            Panel::ThemeOption(index) => {
                let row = &rows[index];
                screen.picker(
                    row.title,
                    list,
                    row.choices.len(),
                    |i| {
                        CleanRow::new(label(&row.choices[i], language), Message::ThemeValue(i))
                            .trailing(checked(row.current == Some(i)))
                    },
                    controls("Apply"),
                );
            }
            Panel::App(setting) => screen.picker(
                setting.title(),
                list,
                setting.count(),
                |i| {
                    let row = CleanRow::new(setting.label(i), Message::AppValue(i))
                        .trailing(checked(prefs.current(setting) == i));
                    match setting {
                        AppSetting::AccentColor => row.swatch(ACCENTS[i].1),
                        AppSetting::GameTransition => row,
                    }
                },
                controls("Apply"),
            ),
        }
    }
}

#[cfg(test)]
mod tests;
