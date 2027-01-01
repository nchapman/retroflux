use super::*;

#[test]
fn overlay_scope_and_entry_filters_are_independent() {
    for menu in [false, true] {
        assert!(visible(None, menu));
        assert!(visible(Some("shared"), menu));
        assert!(!visible(Some("none"), menu));
        assert_eq!(visible(Some("menu"), menu), menu);
        assert_eq!(visible(Some("view"), menu), !menu);
    }
    assert!(includes(Some("START, a x\nleft/right"), "start"));
    assert!(!includes(Some("back,start"), "a"));
    assert!(!includes(Some("wifi cellular"), "battery"));
    assert!(includes(Some("all"), "battery"));
}

#[test]
fn size_menu_never_advertises_game_actions() {
    let mut status = Status {
        menu: false,
        system: false,
        battery: None,
        can_back: true,
        play: true,
        actions: true,
    };
    let actions = |s| {
        prompts(s)
            .filter_map(|(_, label, action)| action.map(|a| (label, a)))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        actions(status),
        [
            ("Settings", Message::Settings),
            ("Play", Message::Confirm),
            ("Back", Message::Back),
            ("Start Fresh", Message::Fresh),
            ("Actions", Message::Actions),
        ]
    );
    status.menu = true;
    assert_eq!(
        actions(status),
        [("Apply", Message::Confirm), ("Back", Message::Back)]
    );
}

#[test]
fn charging_overrides_the_capacity_band() {
    for (percent, band) in [
        (25, "low"),
        (26, "medium"),
        (60, "medium"),
        (61, "high"),
        (90, "high"),
        (91, "full"),
    ] {
        assert_eq!(
            battery_key(Battery {
                percent,
                charging: false
            }),
            format!("icon_icon_battery_{band}")
        );
        assert_eq!(
            battery_key(Battery {
                percent,
                charging: true
            }),
            "icon_icon_battery_charging"
        );
    }
}

#[test]
fn filtered_hints_are_clickable_without_stealing_focus() {
    use retroflux_ui::{Ui, Viewport};
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    fs::write(
        dir.path().join("theme.xml"),
        r#"<theme><view name="system">
        <helpsystem name="help">
            <entries>start, a</entries><scope>view</scope>
            <pos>0.5 0.5</pos><origin>0.5 0.5</origin>
            <entrySpacing>0</entrySpacing>
            <customButtonIcon button="button_a_XBOX">./confirm.svg</customButtonIcon>
        </helpsystem>
        <helpsystem name="menu">
            <entries>b</entries><scope>menu</scope>
            <posDimmed>0.5 0.5</posDimmed><originDimmed>0.5 0.5</originDimmed>
        </helpsystem>
    </view></theme>"#,
    )
    .unwrap();
    let theme = retroflux_theme::Theme::open(dir.path())
        .unwrap()
        .compile("snes", "Super Nintendo", &Default::default(), 2.)
        .unwrap();
    let help = theme
        .view("system")
        .iter()
        .find(|e| e.name == "help")
        .unwrap();
    assert!(button_path(help, "a").unwrap().ends_with("confirm.svg"));
    let mut ui = Ui::default();
    for menu in [false, true] {
        let viewport = Viewport::new(800, 400, 400., 1.).unwrap();
        let mut p = Painter {
            canvas: ui.canvas(viewport),
            visible_rows: &mut Vec::new(),
            assets: &mut Default::default(),
            playback: &mut Default::default(),
            now: std::time::Instant::now(),
            width: 800.,
            height: 400.,
            scale: 1.,
        };
        let status = Status {
            menu,
            system: true,
            battery: None,
            can_back: true,
            play: false,
            actions: false,
        };
        for e in theme.view("system") {
            draw(&mut p, e, status);
        }
        let frame = p.canvas.finish();
        assert_eq!(frame.confirm(), None);
        let mut hits: Vec<_> = (0..800)
            .filter_map(|x| frame.hit_test(x as f32, 200.).copied())
            .collect();
        hits.dedup();
        if menu {
            assert_eq!(hits, [Message::Back]);
        } else {
            assert_eq!(hits, [Message::Settings, Message::Confirm]);
        }
    }
}
