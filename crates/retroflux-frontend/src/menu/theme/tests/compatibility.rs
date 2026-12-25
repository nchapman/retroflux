//! Software rendering and navigation smoke test, not a pixel oracle. Supply
//! trusted source trees explicitly; the test makes no network requests.
use super::*;
use std::path::Path;

#[test]
#[ignore = "requires ESDE and THEME checkouts, see docs/emulationstation-themes.md"]
fn render_upstream_themes() {
    let esde = std::env::var_os("ESDE").expect("set ESDE to ES-DE 0b2897d");
    let art = std::env::var_os("THEME").expect("set THEME to Art Book Next d772d07");
    for name in ["linear-es-de", "modern-es-de", "slate-es-de"] {
        exercise(&Path::new(&esde).join("themes").join(name), "");
    }
    for variant in ["gamelist-list-metadata-cover", "gamelist-grid-cover"] {
        exercise(Path::new(&art), variant);
    }
}

fn exercise(theme: &Path, variant: &str) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let root = base.join("roms");
    let data = base.join("ES-DE");
    let art = data.join("downloaded_media/gb/covers");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::create_dir_all(data.join("gamelists/gb")).unwrap();
    fs::create_dir_all(&art).unwrap();
    for name in ["Alpha.gb", "Bravo.gb", "Charlie.gb"] {
        fs::write(root.join("gb").join(name), []).unwrap();
    }
    fs::write(data.join("gamelists/gb/gamelist.xml"), format!(
        "<gameList><game><path>./Alpha.gb</path><name>Alpha 星 {}</name><desc>{}</desc><favorite>true</favorite></game></gameList>",
        "Long title ".repeat(12), "Descripción — こんにちは. ".repeat(40))).unwrap();
    let mut png = png::Encoder::new(fs::File::create(art.join("Alpha.png")).unwrap(), 8, 12);
    png.set_color(png::ColorType::Rgb);
    png.write_header()
        .unwrap()
        .write_image_data(&[255, 0, 255].repeat(96))
        .unwrap();
    fs::write(art.join("Bravo.png"), b"bad image").unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        base.into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(
        theme,
        Settings {
            variant: variant.into(),
            transitions: "builtin-instant".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut ui = crate::ui::new();
    let mut renderer = SoftwareRenderer::default();
    for (w, h) in [
        (320, 240),
        (640, 480),
        (720, 720),
        (854, 480),
        (1280, 720),
        (1920, 1080),
        (480, 854),
    ] {
        eprintln!("{:?} {variant} {w}x{h}", theme.file_name().unwrap());
        let target = Viewport::new(w, h, 480., 1.).unwrap();
        let mut pixels = vec![0; (w * h) as usize];
        settle_at(&mut menu, &mut ui, target);
        // Recently Played precedes gb. Then visit all three games.
        for row in [1, 0, 1, 2] {
            menu.browser.as_mut().unwrap().select(row);
            let frame = settle_at(&mut menu, &mut ui, target);
            assert_eq!(frame.confirm(), Some(&Message::Browse(row)));
            let browser = menu.browser.as_ref().unwrap();
            let key = Page::library(browser).unwrap().key(row);
            assert!(
                menu.theme.as_mut().unwrap().scenes.get(&key).is_some(),
                "scene failed to compile"
            );
            renderer
                .draw(&mut ui, &frame, &mut pixels, w as usize)
                .unwrap();
            assert!(
                pixels.iter().any(|&pixel| pixel != pixels[0]),
                "blank frame"
            );
            if !key.systems && variant == "gamelist-list-metadata-cover" {
                assert_eq!(pixels.contains(&0xf81f), row == 0, "wrong cover");
            }
            let result = menu.apply(*frame.confirm().unwrap());
            if key.systems {
                assert!(result.is_none());
                settle_at(&mut menu, &mut ui, target);
            } else {
                let expected = ["Alpha.gb", "Bravo.gb", "Charlie.gb"][row];
                assert!(result.unwrap().path.ends_with(expected));
            }
        }
        menu.apply(Message::Back);
    }
}
