//! Compare the compiler's private typed output, without expanding the public API
//! or linking any part of ES-DE into Retroflux. See `mise run theme:oracle`.
use super::*;
use std::collections::BTreeMap;
use std::env;
use std::process::Command;

type Records = BTreeMap<String, String>;

fn choice(out: &mut Records, key: &str, value: &Choice) {
    out.insert(key.into(), value.name.clone());
    for (i, (lang, text)) in value.labels.iter().enumerate() {
        out.insert(format!("{key}/{i}/{lang}"), text.clone());
    }
    if !key.starts_with("scheme/") {
        out.insert(format!("{key}/selectable"), bit(value.selectable));
    }
}

fn bit(value: bool) -> String {
    u8::from(value).to_string()
}

fn manifest(caps: &Capabilities) -> Records {
    let mut out = Records::from([("themeName".into(), caps.theme_name.clone())]);
    for (key, values) in [
        ("aspect", &caps.aspect_ratios),
        ("font", &caps.font_sizes),
        ("language", &caps.languages),
        ("suppress", &caps.suppressed_transition_profiles),
    ] {
        for (i, value) in values.iter().enumerate() {
            out.insert(format!("{key}/{i}"), value.clone());
        }
    }
    for (i, v) in caps.variants.iter().enumerate() {
        let key = format!("variant/{i}");
        choice(&mut out, &key, &v.choice);
        if let Some(name) = &v.no_videos {
            out.insert(format!("{key}/noVideos"), name.clone());
        }
        if let Some((name, media)) = &v.no_media {
            out.insert(format!("{key}/noMedia"), name.clone());
            for (j, kind) in media.iter().enumerate() {
                out.insert(format!("{key}/noMedia/{j}"), kind.clone());
            }
        }
    }
    for (i, v) in caps.color_schemes.iter().enumerate() {
        choice(&mut out, &format!("scheme/{i}"), v);
    }
    for (i, v) in caps.transitions.iter().enumerate() {
        choice(&mut out, &format!("profile/{i}"), &v.choice);
    }
    out
}

fn snapshot(root: &Path, caps: &Capabilities, compiled: &Compiled) -> Records {
    let mut out = manifest(caps);
    let s = &compiled.selection;
    for (field, value) in [
        ("variant", &s.variant),
        ("gamelist", &s.gamelist_variant),
        ("scheme", &s.color_scheme),
        ("font", &s.font_size),
        ("language", &s.language),
        ("aspect", &s.aspect_ratio),
    ] {
        out.insert(format!("selected/{field}"), value.clone());
    }
    out.insert("selected/match".into(), bit(s.automatic_aspect_match));
    for route in [
        "systemToSystem",
        "systemToGamelist",
        "gamelistToSystem",
        "gamelistToGamelist",
        "startupToSystem",
        "startupToGamelist",
    ] {
        let value = match compiled.transitions.animation(route) {
            Animation::Instant => "0",
            Animation::Slide => "1",
            Animation::Fade => "2",
        };
        let mut key = route.to_string();
        key[..1].make_ascii_uppercase();
        out.insert(format!("Transitions{key}"), value.into());
    }
    for (view, elements) in &compiled.views {
        out.insert(format!("view/{view}"), String::new());
        for e in elements {
            let key = format!("view/{view}/{}_{}", e.kind, e.name);
            out.insert(key.clone(), e.kind.clone());
            for (field, value) in &e.properties {
                let data = match value {
                    Value::String(v) => format!("string:{v}"),
                    Value::Path(v) => format!("path:{}", v.strip_prefix(root).unwrap().display()),
                    Value::Pair([x, y]) => format!("pair:{},{}", x.to_bits(), y.to_bits()),
                    Value::Float(v) => format!("float:{}", v.to_bits()),
                    Value::Uint(v) => format!("uint:{v}"),
                    Value::Color(v) => format!("color:{v}"),
                    Value::Bool(v) => format!("bool:{}", bit(*v)),
                };
                out.insert(format!("{key}/{field}"), data);
            }
        }
    }
    out
}

fn reference(root: &Path, system: &str, label: &str, settings: &Settings, aspect: f32) -> Records {
    let output = Command::new(env::var_os("ESDE_ORACLE").expect("set ESDE_ORACLE"))
        .env("ESDE_APPDATA_DIR", "/nonexistent")
        .arg(root)
        .args([
            system,
            label,
            &settings.variant,
            &settings.color_scheme,
            &settings.font_size,
            &settings.language,
            &settings.aspect_ratio,
            &aspect.to_string(),
            &settings.transitions,
            if settings.available_media.is_some() {
                "empty"
            } else {
                "normal"
            },
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ES-DE failed: {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let data = String::from_utf8(output.stdout).unwrap();
    let mut records = Records::new();
    let mut fields = data
        .strip_suffix('\0')
        .expect("truncated ES-DE output")
        .split('\0');
    while let Some(key) = fields.next() {
        assert!(
            records
                .insert(key.to_owned(), fields.next().unwrap().to_owned())
                .is_none(),
            "duplicate ES-DE key: {key}"
        );
    }
    records
}

#[test]
#[ignore = "build the pinned ES-DE oracle and provide THEME"]
fn differential() {
    let root = PathBuf::from(env::var_os("THEME").expect("set THEME"))
        .canonicalize()
        .unwrap();
    eprintln!("Comparing {}", root.file_name().unwrap().to_string_lossy());
    let mut theme = Theme::open(&root).unwrap();
    let caps = theme.capabilities().clone();
    let defaults = Settings {
        language: "automatic".into(),
        aspect_ratio: "automatic".into(),
        transitions: "automatic".into(),
        ..Default::default()
    };
    let mut cases = 0;
    let mut properties = 0;
    let mut compare = |system: &str, aspect: f32, settings: &Settings| {
        let label = format!("Test System ({system})");
        let expected = reference(&root, system, &label, settings, aspect);
        let compiled = theme.compile(system, &label, settings, aspect).unwrap();
        let actual = snapshot(&root, &caps, &compiled);
        if expected != actual {
            let mut keys: Vec<_> = expected
                .keys()
                .chain(actual.keys())
                .filter(|k| expected.get(*k) != actual.get(*k))
                .collect();
            keys.sort();
            keys.dedup();
            for k in keys.iter().take(10) {
                eprintln!(
                    "{k}: ES-DE {:?}, Retroflux {:?}",
                    expected.get(*k),
                    actual.get(*k)
                );
            }
            panic!(
                "{} differences in case {}: {system} {aspect} {settings:?}",
                keys.len(),
                cases + 1
            );
        }
        cases += 1;
        properties += compiled
            .views
            .values()
            .flatten()
            .map(|e| e.properties.len())
            .sum::<usize>();
    };
    for aspect in [4. / 3., 16. / 9., 1., 9. / 16., 1.435] {
        compare("snes", aspect, &defaults);
    }
    for v in &caps.variants {
        for ratio in &caps.aspect_ratios {
            compare(
                "snes",
                4. / 3.,
                &Settings {
                    variant: v.choice.name.clone(),
                    aspect_ratio: ratio.clone(),
                    ..defaults.clone()
                },
            );
        }
        if v.no_media.is_some() || v.no_videos.is_some() {
            compare(
                "gb",
                4. / 3.,
                &Settings {
                    variant: v.choice.name.clone(),
                    available_media: Some(Vec::new()),
                    ..defaults.clone()
                },
            );
        }
        if caps.aspect_ratios.is_empty() {
            compare(
                "snes",
                4. / 3.,
                &Settings {
                    variant: v.choice.name.clone(),
                    ..defaults.clone()
                },
            );
        }
    }
    let mut palettes: Vec<_> = caps.color_schemes.iter().map(|c| c.name.clone()).collect();
    let mut fonts = caps.font_sizes.clone();
    if palettes.is_empty() {
        palettes.push(String::new());
    }
    if fonts.is_empty() {
        fonts.push(String::new());
    }
    for color_scheme in palettes {
        for font in &fonts {
            compare(
                "nes",
                16. / 9.,
                &Settings {
                    color_scheme: color_scheme.clone(),
                    font_size: font.clone(),
                    ..defaults.clone()
                },
            );
        }
    }
    for lang in &caps.languages {
        compare(
            "gb",
            16. / 9.,
            &Settings {
                language: lang.clone(),
                ..defaults.clone()
            },
        );
    }
    for profile in caps
        .transitions
        .iter()
        .map(|p| p.choice.name.as_str())
        .chain(["builtin-instant", "builtin-fade", "builtin-slide"])
    {
        compare(
            "gb",
            16. / 9.,
            &Settings {
                transitions: profile.into(),
                ..defaults.clone()
            },
        );
    }
    for system in env::var("THEME_SYSTEMS")
        .unwrap_or_else(|_| "unknown".into())
        .split_whitespace()
    {
        compare(system, 4. / 3., &defaults);
    }
    eprintln!("ES-DE: {cases} cases, {properties} resolved properties matched exactly");
}
