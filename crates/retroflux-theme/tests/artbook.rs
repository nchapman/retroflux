//! Optional compatibility probe, with no third-party fixtures in the repo.
//! ARTBOOK=/path/to/checkout cargo test -p retroflux-theme --test artbook -- --ignored
use retroflux_theme::{Settings, Theme};
use std::path::PathBuf;

#[test]
#[ignore = "requires an external Art Book Next d772d07 checkout"]
fn artbook() {
    let root =
        PathBuf::from(std::env::var_os("ARTBOOK").expect("set ARTBOOK to a local theme checkout"));
    let mut theme = Theme::open(&root).unwrap();
    let caps = theme.capabilities().clone();
    assert_eq!(caps.variants.len(), 20);
    assert_eq!(caps.color_schemes.len(), 31);
    assert_eq!(caps.transitions.len(), 2);
    assert_eq!(caps.aspect_ratios.len(), 13);
    for variant in &caps.variants {
        for ratio in &caps.aspect_ratios[1..] {
            let settings = Settings {
                variant: variant.choice.name.clone(),
                aspect_ratio: ratio.clone(),
                ..Default::default()
            };
            let compiled = theme.compile("snes", "SNES", &settings, 16. / 9.).unwrap();
            assert!(compiled.view("system").iter().any(
                |e| e.kind == "carousel" && e.path("staticImage").is_some_and(|p| p.is_file())
            ));
            assert!(
                compiled
                    .view("gamelist")
                    .iter()
                    .any(|e| matches!(e.kind.as_str(), "textlist" | "grid"))
            );
            assert_eq!(compiled.view("all").len(), 7);
        }
    }
    for scheme in &caps.color_schemes {
        for font in &caps.font_sizes {
            let settings = Settings {
                color_scheme: scheme.name.clone(),
                font_size: font.clone(),
                ..Default::default()
            };
            let c = theme.compile("nes", "NES", &settings, 4. / 3.).unwrap();
            assert_eq!(c.selection.color_scheme, scheme.name);
            assert_eq!(c.selection.font_size, *font);
        }
    }
    let mut systems = 0;
    for entry in root
        .join("_inc/systems/_metadata-global")
        .read_dir()
        .unwrap()
    {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "xml") {
            systems += 1;
            let system = path.file_stem().unwrap().to_str().unwrap();
            theme
                .compile(system, system, &Settings::default(), 4. / 3.)
                .unwrap();
        }
    }
    assert!(systems >= 200);
    let settings = Settings {
        available_media: Some(Vec::new()),
        ..Default::default()
    };
    let compiled = theme
        .compile("unknown", "Unknown", &settings, 4. / 3.)
        .unwrap();
    assert_ne!(
        compiled.selection.variant,
        compiled.selection.gamelist_variant
    );
}
