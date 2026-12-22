//! Stock settings lists, even when the selected theme cannot draw a browser.
//! ES-DE 0b2897d GuiMenu.cpp:230–523 filters selectable choices, localizes
//! labels and appends only the built-in transitions the theme hasn't hidden.
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use retroflux_theme::{Capabilities, Choice, Settings};
use retroflux_ui::ListState;

use super::{Library, Message, View, item, menu_list, title};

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

#[derive(Default)]
pub(super) struct Picker {
    root: ListState,
    themes: Option<ListState>,
    values: Option<(usize, ListState)>,
}

impl Picker {
    pub fn open_themes(&mut self, current: Option<usize>) {
        self.root.select(0);
        self.themes = Some(ListState::new(current.unwrap_or_default()));
    }

    pub fn choosing_theme(&self) -> bool {
        self.themes.is_some()
    }

    pub fn open(&mut self, index: usize, options: &Options, has_themes: bool) {
        if let Some(row) = options.rows.get(index) {
            self.root.select(index + 1 + usize::from(has_themes));
            self.values = Some((index, ListState::new(row.current.unwrap_or_default())));
        }
    }

    pub fn option(&self) -> Option<usize> {
        self.values.as_ref().map(|(index, _)| *index)
    }

    pub fn back(&mut self) -> bool {
        self.themes.take().is_some() || self.values.take().is_some()
    }

    pub fn cursor(&mut self) -> &mut ListState {
        if let Some(list) = &mut self.themes {
            return list;
        }
        match &mut self.values {
            Some((_, list)) => list,
            None => &mut self.root,
        }
    }

    pub fn view<'a>(
        &'a mut self,
        themes: &'a Themes,
        options: Option<&'a Options>,
        percent: u16,
        body: &mut Vec<View<'a>>,
    ) -> &'static str {
        let current = themes.current(options);
        if let Some(list) = &mut self.themes {
            body.push(title("Theme"));
            body.push(menu_list(list, themes.len(), 48., move |i, selected| {
                item(
                    themes.label(Some(i)),
                    selected,
                    if current == Some(i) { "Current" } else { "" },
                )
                .on_click(Message::SelectTheme(i))
            }));
            "Apply"
        } else if let Some((index, list)) = &mut self.values {
            let options = options.expect("only installed themes have options");
            let language = &options.settings.language;
            let row = &options.rows[*index];
            body.push(title(row.title));
            body.push(menu_list(
                list,
                row.choices.len(),
                48.,
                move |i, selected| {
                    let status = if Some(i) == row.current {
                        "Current"
                    } else {
                        ""
                    };
                    item(label(&row.choices[i], language), selected, status)
                        .on_click(Message::ThemeValue(i))
                },
            ));
            "Apply"
        } else {
            let extra = usize::from(themes.available());
            let rows = options.map_or(&[][..], |o| o.rows.as_slice());
            let language = options.map_or("", |o| o.settings.language.as_str());
            body.push(title("Appearance"));
            body.push(menu_list(
                &mut self.root,
                rows.len() + 1 + extra,
                48.,
                move |i, selected| {
                    if i < extra {
                        return item("Theme", selected, themes.label(current))
                            .on_click(Message::Themes);
                    }
                    let i = i - extra;
                    if i == 0 {
                        return item("UI Size", selected, format!("{percent}%"))
                            .on_click(Message::Sizes);
                    }
                    let row = &rows[i - 1];
                    item(
                        row.title,
                        selected,
                        row.current
                            .map_or("Default", |i| label(&row.choices[i], language)),
                    )
                    .on_click(Message::ThemeOption(i - 1))
                },
            ));
            "Select"
        }
    }
}

#[cfg(test)]
mod tests;
