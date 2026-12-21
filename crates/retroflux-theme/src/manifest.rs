//! Manifest and selection rules: ThemeData.cpp:699–806, 1046–1134, 1199–1828;
//! media precedence: es-app/src/views/ViewController.cpp:1111–1205.
use crate::{
    Diagnostic, Level, Settings,
    xml::{Node, words},
};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const LANGUAGES: &[&str] = &[
    "automatic",
    "en_US",
    "en_GB",
    "id_ID",
    "ms_MY",
    "bs_BA",
    "ca_ES",
    "cs_CZ",
    "de_DE",
    "es_ES",
    "fr_FR",
    "hr_HR",
    "it_IT",
    "hu_HU",
    "nl_NL",
    "pl_PL",
    "pt_BR",
    "pt_PT",
    "ro_RO",
    "ru_RU",
    "sr_RS",
    "fi_FI",
    "sv_SE",
    "vi_VN",
    "ar_SA",
    "ja_JP",
    "ko_KR",
    "zh_CN",
    "zh_TW",
];
const FONTS: &[&str] = &["medium", "large", "small", "x-large", "x-small"];
// These are ES-DE's comparison values, not the quotient of each label.
const ASPECTS: &[(&str, f32)] = &[
    ("automatic", 0.),
    ("16:9", 1.7777),
    ("16:9_vertical", 0.5625),
    ("16:10", 1.6),
    ("16:10_vertical", 0.625),
    ("3:2", 1.5),
    ("3:2_vertical", 0.6667),
    ("4:3", 1.3333),
    ("4:3_vertical", 0.75),
    ("5:3", 1.6667),
    ("5:3_vertical", 0.6),
    ("5:4", 1.25),
    ("5:4_vertical", 0.8),
    ("8:7", 1.1429),
    ("8:7_vertical", 0.875),
    ("19.5:9", 2.1667),
    ("19.5:9_vertical", 0.4615),
    ("20:9", 2.2222),
    ("20:9_vertical", 0.45),
    ("21:9", 2.3703),
    ("21:9_vertical", 0.4219),
    ("32:9", 3.5555),
    ("32:9_vertical", 0.2813),
    ("1:1", 1.),
];
const MEDIA: &[&str] = &[
    "miximage",
    "marquee",
    "screenshot",
    "titlescreen",
    "cover",
    "backcover",
    "3dbox",
    "physicalmedia",
    "fanart",
    "video",
];
const BUILTINS: &[&str] = &["builtin-instant", "builtin-slide", "builtin-fade"];
const ROUTES: &[&str] = &[
    "systemToSystem",
    "systemToGamelist",
    "gamelistToGamelist",
    "gamelistToSystem",
    "startupToSystem",
    "startupToGamelist",
];

#[derive(Clone, Debug, Default)]
pub struct Capabilities {
    pub theme_name: String,
    pub variants: Vec<Variant>,
    pub color_schemes: Vec<Choice>,
    pub font_sizes: Vec<String>,
    pub aspect_ratios: Vec<String>,
    pub languages: Vec<String>,
    pub transitions: Vec<Profile>,
    pub suppressed_transition_profiles: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub name: String,
    /// Locale and display label in engine preference order.
    pub labels: Vec<(String, String)>,
    pub selectable: bool,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub choice: Choice,
    pub no_videos: Option<String>,
    /// Override variant name and the media types to test (any match suffices).
    pub no_media: Option<(String, Vec<String>)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Animation {
    #[default]
    Instant,
    Slide,
    Fade,
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub choice: Choice,
    pub animations: BTreeMap<String, Animation>,
}

impl Profile {
    /// Route names use XML spelling, e.g. `systemToGamelist`.
    pub fn animation(&self, route: &str) -> Animation {
        self.animations.get(route).copied().unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub variant: String,
    pub gamelist_variant: String,
    pub color_scheme: String,
    pub font_size: String,
    pub language: String,
    pub aspect_ratio: String,
    pub automatic_aspect_match: bool,
}

fn animation(s: &str) -> Animation {
    match s {
        "slide" => Animation::Slide,
        "fade" => Animation::Fade,
        _ => Animation::Instant,
    }
}

type Report<'a> = dyn FnMut(&Node, Level, String) + 'a;

fn parse_choice(node: &Node, name: &str, report: &mut Report<'_>) -> Choice {
    let tag = node.tag.as_str();
    let mut choice = Choice {
        name: name.into(),
        selectable: match node.child("selectable") {
            None => tag != "variant",
            Some(value) => !value.text.starts_with(['0', 'f', 'F', 'n', 'N']),
        },
        ..Default::default()
    };
    let mut labels = BTreeMap::new();
    for label in node.named("label") {
        let mut lang = label
            .attr("language")
            .filter(|s| !s.is_empty())
            .unwrap_or("en_US");
        if !LANGUAGES.contains(&lang) {
            report(
                label,
                Level::Warning,
                format!("unsupported label locale {lang:?}; using en_US"),
            );
            lang = "en_US";
        }
        let value = if label.text.is_empty() {
            if tag == "transitions" {
                continue;
            }
            report(label, Level::Warning, "empty label; using name".into());
            name
        } else {
            &label.text
        };
        labels.entry(lang).or_insert(value);
    }
    if labels.is_empty() && tag != "transitions" {
        labels.insert("en_US", name);
    }
    for &lang in &LANGUAGES[1..] {
        if let Some(&label) = labels.get(lang) {
            choice.labels.push((lang.into(), label.into()));
        }
    }
    choice
}

fn parse_variant(node: &Node, choice: Choice, report: &mut Report<'_>) -> Variant {
    let mut variant = Variant {
        choice,
        no_videos: None,
        no_media: None,
    };
    for entry in node.named("override") {
        let target = entry.value("useVariant");
        match entry.value("trigger") {
            "noVideos" if !target.is_empty() => variant.no_videos = Some(target.into()),
            "noMedia" if !target.is_empty() => {
                let mut media: Vec<String> =
                    words(entry.value("mediaType")).map(String::from).collect();
                if media.iter().any(|s| !MEDIA.contains(&s.as_str())) {
                    report(
                        entry,
                        Level::Error,
                        "unsupported mediaType; using miximage".into(),
                    );
                    media.clear();
                }
                if media.is_empty() {
                    media.push("miximage".into());
                }
                variant.no_media = Some((target.into(), media));
            }
            _ => report(
                entry,
                Level::Warning,
                "ignored invalid override trigger or useVariant".into(),
            ),
        }
    }
    variant
}

fn parse_profile(node: &Node, choice: Choice, report: &mut Report<'_>) -> Option<Profile> {
    let mut profile = Profile {
        choice,
        ..Default::default()
    };
    for &route in ROUTES {
        if let Some(entry) = node.child(route) {
            if entry.text.is_empty() {
                report(entry, Level::Warning, format!("empty {route} transition"));
                continue;
            }
            profile
                .animations
                .insert(route.into(), animation(&entry.text));
        }
    }
    if profile.animations.is_empty() {
        return None;
    }
    for (startup, normal) in [
        ("startupToSystem", "systemToSystem"),
        ("startupToGamelist", "gamelistToGamelist"),
    ] {
        if let Some(&fallback) = profile.animations.get(normal) {
            profile.animations.entry(startup.into()).or_insert(fallback);
        }
    }
    Some(profile)
}

impl Capabilities {
    pub(crate) fn parse(root: &Node, file: &Path) -> Self {
        let mut caps = Self {
            theme_name: root.value("themeName").into(),
            ..Default::default()
        };
        let mut report = |node: &Node, level, message| {
            if caps.diagnostics.len() >= 1024 {
                return;
            }
            caps.diagnostics.push(Diagnostic {
                file: file.into(),
                line: node.line,
                level,
                message,
            });
        };
        let mut supported = |tag: &str, choices: &[&str]| {
            let mut entries = HashSet::new();
            for node in root.named(tag) {
                if !choices.contains(&node.text.as_str()) || !entries.insert(node.text.as_str()) {
                    report(
                        node,
                        Level::Warning,
                        format!("ignored unsupported or duplicate {tag} {:?}", node.text),
                    );
                }
            }
            if !entries.is_empty() && choices[0] == "automatic" {
                entries.insert("automatic");
            }
            choices
                .iter()
                .copied()
                .filter(|s| entries.contains(s))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        caps.aspect_ratios = supported(
            "aspectRatio",
            &ASPECTS.iter().map(|a| a.0).collect::<Vec<_>>(),
        );
        caps.font_sizes = supported("fontSize", FONTS);
        caps.languages = supported("language", LANGUAGES);
        if !caps.languages.is_empty() && !has(&caps.languages, "en_US") {
            report(
                root,
                Level::Error,
                "language support disabled: missing mandatory en_US".into(),
            );
            caps.languages.clear();
        }
        let mut seen = HashSet::new();
        for node in &root.children {
            let tag = node.tag.as_str();
            if !matches!(tag, "variant" | "colorScheme" | "transitions") {
                continue;
            }
            let name = node.attr("name").unwrap_or_default();
            if name.is_empty()
                || (tag == "variant" && name == "all")
                || (tag == "transitions" && BUILTINS.contains(&name))
                || seen.contains(&(tag, name))
            {
                report(
                    node,
                    Level::Warning,
                    format!("ignored missing, reserved or duplicate {tag} name {name:?}"),
                );
                continue;
            }
            let choice = parse_choice(node, name, &mut report);
            match tag {
                "colorScheme" => caps.color_schemes.push(choice),
                "variant" => caps.variants.push(parse_variant(node, choice, &mut report)),
                "transitions" => {
                    let Some(profile) = parse_profile(node, choice, &mut report) else {
                        continue;
                    };
                    caps.transitions.push(profile);
                }
                _ => unreachable!(),
            }
            seen.insert((tag, name));
        }
        for variant in &mut caps.variants {
            // Validate only after all declarations; forward references work.
            let mut valid = |name: &str| {
                if seen.contains(&("variant", name)) {
                    true
                } else {
                    report(
                        root,
                        Level::Warning,
                        format!("ignored unknown useVariant {name:?}"),
                    );
                    false
                }
            };
            variant.no_videos = variant.no_videos.take().filter(|v| valid(v));
            variant.no_media = variant.no_media.take().filter(|(v, _)| valid(v));
        }
        for entry in root
            .named("suppressTransitionProfiles")
            .flat_map(|n| n.named("entry"))
        {
            if BUILTINS.contains(&entry.text.as_str()) {
                caps.suppressed_transition_profiles.push(entry.text.clone());
            } else {
                report(
                    entry,
                    Level::Warning,
                    format!("ignored unknown builtin {:?}", entry.text),
                );
            }
        }
        caps.suppressed_transition_profiles.sort();
        caps.suppressed_transition_profiles.dedup();
        caps
    }

    pub(crate) fn select(&self, settings: &Settings, aspect: f32) -> Selection {
        let variant = self
            .variants
            .iter()
            .find(|v| v.choice.name == settings.variant)
            .or(self.variants.first());
        let name = variant.map(|v| v.choice.name.as_str()).unwrap_or_default();
        let mut gamelist = name;
        if let (Some(v), Some(available)) = (variant, &settings.available_media) {
            let present: HashSet<_> = available.iter().map(String::as_str).collect();
            if let Some((target, kinds)) = &v.no_media
                && !kinds.iter().any(|k| present.contains(k.as_str()))
            {
                gamelist = target;
            } else if let Some(target) = &v.no_videos
                && !present.contains("video")
            {
                gamelist = target;
            }
        }
        let mut ratio = choose(
            &settings.aspect_ratio,
            self.aspect_ratios.iter().map(String::as_str),
        );
        let mut exact = false;
        if ratio == "automatic" {
            // Upstream seeds with 16:9 even if not declared by the theme.
            ratio = "16:9".into();
            let mut best = (aspect - 1.7777).abs();
            for &(key, value) in &ASPECTS[1..] {
                if has(&self.aspect_ratios, key) {
                    let diff = (aspect - value).abs();
                    exact |= diff < 0.01;
                    if diff < best {
                        ratio = key.into();
                        best = diff;
                    }
                }
            }
        }
        let lang = &settings.language;
        let language = if self.languages.is_empty() {
            String::new()
        } else if lang != "automatic" && has(&self.languages, lang) {
            lang.clone()
        } else {
            self.languages
                .iter()
                .skip(1)
                .find(|l| l.get(..2) == lang.get(..2))
                .cloned()
                .unwrap_or_else(|| "en_US".into())
        };
        Selection {
            variant: name.into(),
            gamelist_variant: gamelist.into(),
            language,
            aspect_ratio: ratio,
            automatic_aspect_match: exact,
            color_scheme: choose(
                &settings.color_scheme,
                self.color_schemes.iter().map(|c| c.name.as_str()),
            ),
            font_size: choose(
                &settings.font_size,
                self.font_sizes.iter().map(String::as_str),
            ),
        }
    }

    pub(crate) fn profile(&self, setting: &str, selected: Option<&str>) -> Profile {
        let name = if matches!(setting, "" | "automatic") {
            selected
                .or_else(|| self.transitions.first().map(|p| p.choice.name.as_str()))
                .unwrap_or("builtin-instant")
        } else {
            setting
        };
        if let Some(p) = self.transitions.iter().find(|p| p.choice.name == name) {
            return p.clone();
        }
        let name = if BUILTINS.contains(&name) && !has(&self.suppressed_transition_profiles, name) {
            name
        } else {
            "builtin-instant"
        };
        let style = animation(name.trim_start_matches("builtin-"));
        Profile {
            choice: Choice {
                name: name.into(),
                selectable: true,
                ..Default::default()
            },
            animations: ROUTES.iter().map(|&r| (r.into(), style)).collect(),
        }
    }
}

fn choose<'a>(setting: &str, mut values: impl Iterator<Item = &'a str> + Clone) -> String {
    values
        .clone()
        .find(|&s| s == setting)
        .or_else(|| values.next())
        .unwrap_or_default()
        .into()
}
pub(crate) fn has(values: &[String], key: &str) -> bool {
    values.iter().any(|s| s == key)
}
