//! Stock settings lists, even when the selected theme cannot draw a browser.
//! ES-DE 0b2897d GuiMenu.cpp:230–523 filters selectable choices, localizes
//! labels and appends only the built-in transitions the theme hasn't hidden.
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use retroflux_theme::{Capabilities, Choice, Settings};
use retroflux_ui::{Color, ListState, Navigation};

use super::level::Level;
use super::{AppSetting, Library, Menu, Message, Movement, checked, controls};
use retroflux_ui::clean::{
    Header, Hint, Icon, MINT, Row as CleanRow, Screen, Trailing, Transition,
};

mod licenses;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeSetting {
    ColorScheme,
    Variant,
    FontSize,
    AspectRatio,
    Transitions,
    VideoPreviews,
    Animations,
    Language,
    NavigationSounds,
}

impl ThemeSetting {
    // Also the stable keys of existing per-theme preference files.
    fn title(self) -> &'static str {
        match self {
            Self::ColorScheme => "Color Scheme",
            Self::Variant => "Variant",
            Self::FontSize => "Font Size",
            Self::AspectRatio => "Aspect Ratio",
            Self::Transitions => "Transitions",
            Self::VideoPreviews => "Video Previews",
            Self::Animations => "Animations",
            Self::Language => "Language",
            Self::NavigationSounds => "Navigation Sounds",
        }
    }
}

struct Row {
    setting: ThemeSetting,
    default: Option<usize>,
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
            .any(|row| row.setting.title() == title && row.current == Some(0))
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
        let mut add = |setting: ThemeSetting,
                       field: fn(&mut Settings) -> &mut String,
                       mut choices: Vec<Choice>| {
            // A hidden first variant can still be the compiler's default.
            let default = choices.first().is_some_and(|c| c.selectable).then_some(0);
            choices.retain(|c| c.selectable);
            if choices.is_empty() {
                return;
            }
            let saved = preference(&text, setting.title());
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
                setting,
                default,
                field: Some(field),
                choices,
                current,
                saved,
            });
        };
        let names = |list: &[String]| list.iter().map(|s| simple(s)).collect();
        add(
            ThemeSetting::Variant,
            |s| &mut s.variant,
            caps.variants.iter().map(|v| v.choice.clone()).collect(),
        );
        add(
            ThemeSetting::ColorScheme,
            |s| &mut s.color_scheme,
            caps.color_schemes.clone(),
        );
        add(
            ThemeSetting::FontSize,
            |s| &mut s.font_size,
            names(&caps.font_sizes),
        );
        add(
            ThemeSetting::AspectRatio,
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
        add(
            ThemeSetting::Transitions,
            |s| &mut s.transitions,
            transitions,
        );
        add(
            ThemeSetting::Language,
            |s| &mut s.language,
            names(&caps.languages),
        );
        for setting in [
            ThemeSetting::VideoPreviews,
            ThemeSetting::Animations,
            ThemeSetting::NavigationSounds,
        ] {
            if setting == ThemeSetting::NavigationSounds && !cfg!(feature = "theme-sounds") {
                continue;
            }
            let saved = preference(&text, setting.title());
            rows.push(Row {
                setting,
                default: Some(0),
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
                    .filter_map(|row| Some((row.setting.title(), row.saved?))),
            )
        {
            retroflux_core::log!("Could not save theme settings: {}", error.kind());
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

/// Read-only facts for the library. Renderer describes the active library
/// presenter, not a game's graphics API or a configured preference.
pub struct DeviceInfo {
    pub model: String,
    pub firmware: String,
    pub library_renderer: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceDetail {
    Battery,
    Model,
    Firmware,
    Renderer,
}

impl DeviceDetail {
    const ALL: [Self; 4] = [Self::Battery, Self::Model, Self::Firmware, Self::Renderer];

    fn row(self, info: &DeviceInfo, battery: Option<super::Battery>) -> (&'static str, String) {
        match self {
            Self::Battery => (
                "Battery",
                match battery {
                    Some(b) if b.percent <= 100 => {
                        let status = if b.charging {
                            "Charging"
                        } else {
                            "Not charging"
                        };
                        format!("{}% · {status}", b.percent)
                    }
                    _ => "Unavailable".into(),
                },
            ),
            Self::Model => ("Model", info.model.clone()),
            Self::Firmware => ("Firmware", info.firmware.clone()),
            Self::Renderer => ("Library renderer", info.library_renderer.into()),
        }
    }
}

#[derive(Default)]
pub(super) struct Preferences {
    pub(super) info: Option<DeviceInfo>,
    pub(super) brightness: Option<Level>,
    pub(super) speaker_volume: Option<Level>,
    transition: usize,
    accent: usize,
}

impl Preferences {
    fn device_rows(&self) -> Vec<Message> {
        let mut rows: Vec<_> = [Message::Brightness, Message::SpeakerVolume]
            .into_iter()
            .filter(|&action| self.level(action).is_some())
            .collect();
        if self.info.is_some() {
            rows.extend(DeviceDetail::ALL.map(Message::DeviceDetail));
        }
        rows
    }

    pub(super) fn level(&self, action: Message) -> Option<&Level> {
        match action {
            Message::Brightness => self.brightness.as_ref(),
            Message::SpeakerVolume => self.speaker_volume.as_ref(),
            _ => None,
        }
    }

    pub(super) fn level_mut(&mut self, action: Message) -> Option<&mut Level> {
        match action {
            Message::Brightness => self.brightness.as_mut(),
            Message::SpeakerVolume => self.speaker_volume.as_mut(),
            _ => None,
        }
    }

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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Panel {
    Themes,
    ThemeOption(usize),
    App(AppSetting),
}

impl Panel {
    fn count(self, themes: &Themes, rows: &[Row]) -> usize {
        match self {
            Self::Themes => themes.len().max(1),
            Self::App(setting) => setting.count(),
            Self::ThemeOption(index) => rows[index].choices.len(),
        }
    }
}

pub(super) struct Picker {
    tabs: Vec<Vec<Message>>,
    names: Vec<&'static str>,
    tab: usize,
    /// Name of the Retroflux folder, if the player can change it here.
    folder: Option<String>,
    root: ListState,
    panel: Option<(Panel, ListState)>,
    pub(super) licenses: Option<licenses::Licenses>,
}

// With no discovered installations the current browser is still a real choice.
// A theme supplied by the host need not be in the installation directory.
impl Themes {
    fn active(&self, options: Option<&Options>) -> Option<usize> {
        if self.available() {
            self.current(options)
        } else {
            Some(0)
        }
    }

    fn name(&self, index: Option<usize>, options: Option<&Options>) -> &str {
        if self.available() {
            self.label(index)
        } else if options.is_some() {
            "External"
        } else {
            "Stock"
        }
    }
}

pub(super) fn picker_controls() -> [Hint<'static, Message>; 2] {
    [
        Hint::new("B", "Cancel", Message::Back),
        Hint::new("A", "Apply", Message::Confirm),
    ]
}

fn step(current: Option<usize>, count: usize, right: bool) -> usize {
    match current {
        Some(i) if right => (i + 1) % count,
        Some(i) => (i + count - 1) % count,
        None if right => 0,
        None => count - 1,
    }
}

impl Picker {
    pub fn new(options: Option<&Options>, folder: Option<String>, prefs: &Preferences) -> Self {
        use ThemeSetting::*;
        let mut tabs = [
            (
                "Appearance",
                vec![
                    Message::Themes,
                    Message::Sizes,
                    Message::AppOption(AppSetting::AccentColor),
                ],
            ),
            (
                "Display",
                vec![Message::AppOption(AppSetting::GameTransition)],
            ),
            (
                "General",
                folder
                    .as_ref()
                    .map(|_| Message::LibraryFolder)
                    .into_iter()
                    .collect(),
            ),
            ("Device", prefs.device_rows()),
        ];
        // Resolve once per theme. Keep the runtime's option indices independent
        // of tab order and of the other choices present in the manifest.
        if let Some(options) = options {
            for ((_, tab), settings) in tabs.iter_mut().zip([
                &[ColorScheme, Variant, FontSize][..],
                &[AspectRatio, Transitions, VideoPreviews, Animations],
                &[Language, NavigationSounds],
            ]) {
                tab.extend(settings.iter().filter_map(|setting| {
                    let index = options
                        .rows
                        .iter()
                        .position(|row| row.setting == *setting)?;
                    Some(Message::ThemeOption(index))
                }));
            }
        }
        tabs[2].1.push(Message::Licenses);
        let (names, tabs): (Vec<_>, Vec<_>) = tabs
            .into_iter()
            .filter(|(_, rows)| !rows.is_empty())
            .unzip();
        let mut root = ListState::default();
        root.fit(tabs[0].len(), 1);
        Self {
            tabs,
            names,
            tab: 0,
            folder,
            root,
            panel: None,
            licenses: None,
        }
    }

    fn count(&self) -> usize {
        self.tabs.len()
    }

    pub fn select_tab(&mut self, index: usize) -> bool {
        if index < self.count() && (self.tab != index || self.root.selected() != Some(0)) {
            self.tab = index;
            self.root.select(0);
            self.root.fit(self.tabs[index].len(), 1);
            return true;
        }
        false
    }

    pub fn focus(&mut self, action: Message) -> Option<()> {
        let index = self.tabs[self.tab]
            .iter()
            .position(|&item| item == action)?;
        self.root.select(index);
        Some(())
    }

    pub(super) fn showing_device(&self) -> bool {
        matches!(
            self.selected(),
            Message::Brightness | Message::SpeakerVolume | Message::DeviceDetail(_)
        )
    }

    fn selected(&self) -> Message {
        self.tabs[self.tab][self.root.selected().unwrap_or_default()]
    }

    pub fn active_list(
        &mut self,
        themes: &Themes,
        options: Option<&Options>,
    ) -> (&mut ListState, usize) {
        let Some((panel, list)) = &mut self.panel else {
            return (&mut self.root, self.tabs[self.tab].len());
        };
        let rows = options.map_or(&[][..], |o| o.rows.as_slice());
        (list, panel.count(themes, rows))
    }

    pub fn choosing_theme(&self) -> bool {
        matches!(self.panel, Some((Panel::Themes, _)))
    }

    pub fn panel(&self) -> Option<Panel> {
        self.panel.as_ref().map(|(panel, _)| *panel)
    }

    // Resolve each new panel against the committed settings, once per
    // opening. Unrelated notifications must not reset an in-progress choice.
    pub fn focus_choice(
        &mut self,
        themes: &Themes,
        options: Option<&Options>,
        prefs: &Preferences,
    ) {
        let Some((panel, cursor)) = &mut self.panel else {
            return;
        };
        let rows = options.map_or(&[][..], |o| o.rows.as_slice());
        let current = match *panel {
            Panel::Themes => themes.active(options).unwrap_or_default(),
            Panel::ThemeOption(i) => rows[i].current.unwrap_or_default(),
            Panel::App(setting) => prefs.current(setting),
        };
        *cursor = ListState::new(current);
        cursor.fit(panel.count(themes, rows), 1);
    }

    pub fn show(&mut self, panel: Panel) {
        self.panel = Some((panel, ListState::default()));
    }

    pub fn open(&mut self, index: usize, options: &Options) -> Option<usize> {
        let row = options.rows.get(index)?;
        if row.field.is_none() {
            return Some(usize::from(row.current == Some(0)));
        }
        self.show(Panel::ThemeOption(index));
        None
    }

    pub fn apply_app(&mut self, prefs: &mut Preferences, index: usize) -> Option<()> {
        if let Some((Panel::App(setting), _)) = self.panel
            && index < setting.count()
        {
            prefs.set(setting, index);
            self.back();
            return Some(());
        }
        None
    }

    pub fn at_root(&self) -> bool {
        self.panel.is_none() && self.licenses.is_none()
    }

    pub fn option(&self) -> Option<usize> {
        match self.panel {
            Some((Panel::ThemeOption(index), _)) => Some(index),
            _ => None,
        }
    }

    pub fn back(&mut self) -> bool {
        if let Some(licenses) = &mut self.licenses {
            if !licenses.back() {
                self.licenses = None;
            }
            return true;
        }
        self.panel.take().is_some()
    }

    pub fn draw(
        &mut self,
        screen: &mut Screen<'_, Message>,
        themes: &Themes,
        options: Option<&Options>,
        percent: u16,
        prefs: &Preferences,
        battery: Option<super::Battery>,
    ) {
        let current = themes.active(options);
        let rows = options.map_or(&[][..], |o| o.rows.as_slice());
        let language = options.map_or("", |o| o.settings.language.as_str());
        screen.tabs(&self.names, self.tab, Message::AppTab);
        let help = match self.selected() {
            Message::AppOption(AppSetting::AccentColor) => {
                "Stock uses this color for both the selection and background tint."
            }
            Message::AppOption(AppSetting::GameTransition) => {
                "Choose the effect when launching or quitting a game."
            }
            Message::LibraryFolder => "Your games, saves and BIOS files live here.",
            Message::Licenses => "Meet the people and projects behind Retroflux.",
            _ => "",
        };
        let reset = match self.selected() {
            Message::ThemeOption(i) => rows[i].default.is_some(),
            Message::Themes => themes.available() || options.is_none(),
            Message::LibraryFolder
            | Message::Licenses
            | Message::Brightness
            | Message::SpeakerVolume
            | Message::DeviceDetail(_) => false,
            _ => true,
        };
        let default = reset.then_some(Hint::new("X", "Default", Message::AppDefault));
        if let Message::DeviceDetail(detail) = self.selected() {
            let help = if detail == DeviceDetail::Renderer {
                "The library and a game can use different renderers."
            } else {
                "Device information is read-only."
            };
            screen.footer(help, [Hint::new("B", "Back", Message::Back)]);
        } else if let Some(level) = prefs.level(self.selected()) {
            let retry = level
                .unavailable()
                .then_some(Hint::new("A", "Retry", Message::Confirm));
            let help = if level.unavailable() {
                "Retry to read the current level."
            } else if level.muted() {
                "Speaker muted. Changing the level won’t turn sound on."
            } else if self.selected() == Message::SpeakerVolume {
                "Left and right adjust speaker volume."
            } else {
                "Left and right adjust screen brightness."
            };
            screen.footer(
                help,
                [Hint::new("B", "Back", Message::Back)]
                    .into_iter()
                    .chain(retry),
            );
        } else {
            let verb = if self.selected() == Message::Licenses {
                "View"
            } else {
                "Change"
            };
            screen.footer(help, default.into_iter().chain(controls(verb)));
        }
        let actions = &self.tabs[self.tab];
        screen.list(&mut self.root, actions.len(), |i| {
            let action = actions[i];
            let row = match action {
                Message::DeviceDetail(detail) => {
                    let (title, value) = detail.row(prefs.info.as_ref().unwrap(), battery);
                    return CleanRow::new(title, action).trailing(Trailing::Value(value.into()));
                }
                Message::Brightness | Message::SpeakerVolume => {
                    let level = prefs.level(action).unwrap();
                    let title = if action == Message::Brightness {
                        "Brightness"
                    } else {
                        "Speaker volume"
                    };
                    let row = CleanRow::new(title, action)
                        .trailing(Trailing::Value(level.label().into()));
                    if !level.has_reading() {
                        return row;
                    }
                    row
                }
                Message::Themes => CleanRow::new("Theme", action)
                    .trailing(Trailing::Value(themes.name(current, options).into())),
                Message::Licenses => {
                    return CleanRow::new("Licenses & Credits", action).trailing(Trailing::Chevron);
                }
                Message::LibraryFolder => {
                    return CleanRow::new("Retroflux Folder", action).trailing(Trailing::Value(
                        self.folder.clone().unwrap_or_default().into(),
                    ));
                }
                Message::Sizes => CleanRow::new("UI Size", action)
                    .trailing(Trailing::Value(format!("{percent}%").into())),
                Message::AppOption(setting) => {
                    let row = CleanRow::new(setting.title(), action).trailing(Trailing::Value(
                        setting.label(prefs.current(setting)).into(),
                    ));
                    match setting {
                        AppSetting::AccentColor => row.swatch(prefs.accent()),
                        AppSetting::GameTransition => row,
                    }
                }
                Message::ThemeOption(index) => {
                    let row = &rows[index];
                    let choice = CleanRow::new(row.setting.title(), action);
                    if row.field.is_none() {
                        return choice.trailing(Trailing::Switch(row.current == Some(0)));
                    }
                    choice.trailing(Trailing::Value(
                        row.current
                            .map_or("Default", |i| label(&row.choices[i], language))
                            .into(),
                    ))
                }
                _ => unreachable!("only settings are added to tabs"),
            };
            row.steps(Message::Step(i, false), Message::Step(i, true))
        });

        let Some((panel, list)) = &mut self.panel else {
            return;
        };
        let count = panel.count(themes, rows);
        match *panel {
            Panel::Themes => screen.picker(
                "Theme",
                list,
                count,
                |i| {
                    CleanRow::new(themes.name(Some(i), options), Message::SelectTheme(i))
                        .trailing(checked(current == Some(i)))
                },
                picker_controls(),
            ),
            Panel::ThemeOption(index) => {
                let row = &rows[index];
                screen.picker(
                    row.setting.title(),
                    list,
                    count,
                    |i| {
                        CleanRow::new(label(&row.choices[i], language), Message::ThemeValue(i))
                            .trailing(checked(row.current == Some(i)))
                    },
                    picker_controls(),
                );
            }
            Panel::App(setting) => screen.picker(
                setting.title(),
                list,
                count,
                |i| {
                    let row = CleanRow::new(setting.label(i), Message::AppValue(i))
                        .trailing(checked(prefs.current(setting) == i));
                    match setting {
                        AppSetting::AccentColor => row.swatch(ACCENTS[i].1),
                        AppSetting::GameTransition => row,
                    }
                },
                picker_controls(),
            ),
        }
    }
}

impl Menu {
    /// Seed App Settings once; the player can still change it during the session.
    #[cfg(feature = "playback")]
    pub(crate) fn configure_game_transition(&mut self, value: &str) {
        if let Some(index) = Transition::ALL
            .iter()
            .position(|effect| effect.name().eq_ignore_ascii_case(value))
        {
            self.preferences.set(AppSetting::GameTransition, index);
        } else {
            eprintln!("Ignoring unknown RETROFLUX_GAME_TRANSITION={value:?}");
        }
    }

    pub(crate) fn set_device_info(&mut self, info: DeviceInfo) {
        self.preferences.info = Some(info);
    }

    pub(crate) fn set_brightness_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8)> + Send + Sync + 'static,
    ) {
        self.preferences.brightness.get_or_insert_with(|| {
            Level::new(self.wake.clone(), move |request| {
                provider(request).map(|(value, max)| (value, max, false))
            })
        });
    }

    pub(crate) fn set_live_brightness_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8)> + Send + Sync + 'static,
    ) {
        if self.preferences.brightness.is_none() {
            self.set_brightness_provider(provider);
            self.live_brightness = true;
        }
    }

    pub(crate) fn set_speaker_volume_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + Sync + 'static,
    ) {
        self.preferences
            .speaker_volume
            .get_or_insert_with(|| Level::new(self.wake.clone(), provider));
    }

    pub(crate) fn set_live_speaker_volume_provider(
        &mut self,
        provider: impl Fn(Option<u8>) -> Option<(u8, u8, bool)> + Send + Sync + 'static,
    ) {
        if self.preferences.speaker_volume.is_none() {
            self.preferences.speaker_volume =
                Some(Level::new(self.wake.clone(), provider).with_percent_label());
            self.live_volume = true;
        }
    }

    pub(super) fn open_settings(&mut self) {
        self.picker = Some(Picker::new(
            self.theme.as_ref().map(|t| &t.options),
            self.folder.clone(),
            &self.preferences,
        ));
    }

    pub(super) fn navigate_settings(&mut self, movement: Movement, repeat: bool) -> bool {
        let picker = self.picker.as_mut().unwrap();
        if let Some(licenses) = &mut picker.licenses {
            return movement.apply(licenses.cursor(), true);
        }
        let direction = match movement {
            Movement::Left => Movement::List(Navigation::Up),
            Movement::Right => Movement::List(Navigation::Down),
            other => other,
        };
        if let Some((sizes, _)) = &mut self.sizes {
            return direction.apply(sizes, true);
        }
        if let Some((_, cursor)) = &mut picker.panel {
            return direction.apply(cursor, repeat);
        }
        match movement {
            Movement::PreviousGroup
            | Movement::NextGroup
            | Movement::List(Navigation::PageUp | Navigation::PageDown) => {
                let next = matches!(
                    movement,
                    Movement::NextGroup | Movement::List(Navigation::PageDown)
                );
                picker.select_tab(step(Some(picker.tab), picker.count(), next));
                true
            }
            Movement::Left | Movement::Right => {
                if repeat
                    && let Message::ThemeOption(index) = picker.selected()
                    && self.theme.as_ref().unwrap().options.rows[index]
                        .field
                        .is_none()
                {
                    return false;
                }
                self.adjust_setting(Some(matches!(movement, Movement::Right)))
            }
            _ => movement.apply(&mut picker.root, repeat),
        }
    }

    pub(super) fn step_setting(&mut self, index: usize, right: bool) -> bool {
        let picker = self.picker.as_mut().unwrap();
        if index >= picker.tabs[picker.tab].len() {
            return false;
        }
        let moved = picker.root.selected() != Some(index);
        picker.root.select(index);
        self.adjust_setting(Some(right)) || moved
    }

    // None restores the native default. A hidden first variant isn't a
    // selectable default; don't silently replace it with the first visible one.
    pub(super) fn adjust_setting(&mut self, right: Option<bool>) -> bool {
        match self.picker.as_ref().unwrap().selected() {
            action @ (Message::Brightness | Message::SpeakerVolume) => {
                let level = self.preferences.level_mut(action).unwrap();
                return right.is_some_and(|right| level.step(right));
            }
            Message::Sizes => {
                let size = self.percent();
                let next = right.map_or(100, |right| {
                    size.saturating_add_signed(if right { 5 } else { -5 })
                        .clamp(75, 125)
                });
                if size == next {
                    return false;
                }
                self.dispatch(Message::Zoom(next));
            }
            Message::AppOption(setting) => {
                let value = right.map_or(0, |right| {
                    step(
                        Some(self.preferences.current(setting)),
                        setting.count(),
                        right,
                    )
                });
                if self.preferences.current(setting) == value {
                    return false;
                }
                self.preferences.set(setting, value);
            }
            Message::Themes => {
                if !self.themes.available() {
                    return false;
                }
                let current = self
                    .themes
                    .current(self.theme.as_ref().map(|theme| &theme.options));
                let next = right.map_or(0, |right| step(current, self.themes.len(), right));
                if current == Some(next) {
                    return false;
                }
                // Explicit confirmation returns to the library. Inline changes
                // keep the menu open and refresh the available theme options.
                match self.switch_theme(next) {
                    Ok(()) => self.open_settings(),
                    Err(error) => {
                        self.dialog = Some(super::Dialog::notice(
                            "Could not load theme",
                            error.to_string(),
                        ))
                    }
                }
            }
            Message::ThemeOption(index) => {
                let theme = self.theme.as_mut().unwrap();
                let row = &theme.options.rows[index];
                let value = match right {
                    Some(right) => step(row.current, row.choices.len(), right),
                    None => match row.default {
                        Some(value) => value,
                        None => return false,
                    },
                };
                if row.current == Some(value) {
                    return false;
                }
                if let Err(error) = theme.choose(index, value) {
                    retroflux_core::log!("Could not apply theme setting: {error}");
                }
            }
            Message::LibraryFolder | Message::Licenses | Message::DeviceDetail(_) => return false,
            _ => unreachable!("only settings are added to tabs"),
        }
        true
    }
}

#[cfg(test)]
mod tests;
