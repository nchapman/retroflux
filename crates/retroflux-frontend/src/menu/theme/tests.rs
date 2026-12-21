use super::*;
use crate::menu::{EXTENSIONS, Library};
use retroflux_ui::SoftwareRenderer;
use std::fs;

fn fixture(xml: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    fs::write(
        dir.path().join("theme.xml"),
        format!("<theme>{xml}</theme>"),
    )
    .unwrap();
    dir
}

fn viewport() -> Viewport {
    Viewport::new(640, 480, 480., 1.).unwrap()
}

fn settle(menu: &mut Menu, ui: &mut Ui) -> Frame<Message> {
    let mut frame = menu.layout(ui, viewport());
    let deadline = Instant::now() + Duration::from_secs(5);
    while menu.loading() {
        assert!(Instant::now() < deadline, "theme or library didn't settle");
        if menu.update() {
            frame = menu.layout(ui, viewport());
        } else {
            std::thread::yield_now();
        }
    }
    frame
}

#[test]
fn implicit_primary_keeps_themes_with_only_secondary_layers_navigable() {
    let dir = fixture(
        r#"<view name="system,gamelist"><text name="title"><text>Title</text></text></view>"#,
    );
    let mut ui = crate::ui::new();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(frame.hit_test(320., 240.), Some(&Message::Open(0)));
    assert_eq!(frame.hit_test(540., 240.), Some(&Message::Open(1)));
    menu.apply(Message::Open(1));
    let games = settle(&mut menu, &mut ui);
    assert_eq!(games.hit_test(5., 50.), Some(&Message::Favorite(1, 0)));
}

#[test]
fn carousel_grid_and_stock_picker_share_focus_and_navigation() {
    let dir = fixture(
        r#"
        <view name="system"><carousel name="systems"><pos>0 0</pos><size>1 1</size><maxItemCount>4</maxItemCount></carousel></view>
        <view name="gamelist"><grid name="games"><pos>0 0</pos><size>1 1</size><itemSize>0.25 0.25</itemSize><itemScale>1</itemScale></grid></view>"#,
    );
    let mut ui = crate::ui::new();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(frame.hit_test(320., 240.), Some(&Message::Open(0)));
    assert_eq!(frame.hit_test(480., 240.), Some(&Message::Open(1)));
    assert!(menu.navigate(Movement::Left, false));
    let open = *settle(&mut menu, &mut ui).confirm().unwrap();
    assert_eq!(open, Message::Open(9));
    menu.apply(open);
    let grid = settle(&mut menu, &mut ui);
    assert_eq!(grid.hit_test(161., 125.), Some(&Message::Favorite(9, 5)));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Favorite(9, 5))
    );
    menu.apply(Message::Sizes);
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Zoom(100))
    );
    menu.apply(Message::Back);
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Favorite(9, 5))
    );
    menu.apply(Message::Back);
    assert_eq!(settle(&mut menu, &mut ui).confirm(), Some(&open));
}

#[test]
fn themed_browser_keeps_the_system_through_subfolders_and_launch() {
    let dir = fixture(r#"<view name="system"><textlist name="systems"/></view>"#);
    let system = dir.path().join("gb");
    fs::create_dir(&system).unwrap();
    fs::write(system.join("theme.xml"), r#"<theme><include>../theme.xml</include><view name="gamelist"><textlist name="games"><pos>0.5 0</pos><size>0.5 1</size></textlist></view></theme>"#).unwrap();
    let root = dir.path().join("roms");
    let folder = root.join("Game Boy (gb)/Puzzles");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("Shapes.gb"), []).unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().to_owned(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    for _ in 0..2 {
        let frame = settle(&mut menu, &mut ui);
        assert!(menu.apply(*frame.confirm().unwrap()).is_none());
    }
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(frame.hit_test(20., 10.), None);
    assert_eq!(frame.hit_test(340., 10.), Some(&Message::Browse(0)));
    assert_eq!(
        menu.apply(*frame.confirm().unwrap()).unwrap().path,
        folder.join("Shapes.gb")
    );
}

#[test]
fn software_composition_respects_origin_tint_z_order_visibility_and_default_image() {
    let dir = fixture(
        r#"<view name="system">
      <textlist name="list"><pos>0 0</pos><size>1 0.3</size></textlist>
      <image name="a"><pos>0.5 0.75</pos><origin>0.5 0.5</origin><size>0.25 0.25</size><path>./absent.png</path><default>./rect.svg</default><color>ff0000</color><zIndex>3</zIndex></image>
      <image name="b"><size>1 1</size><path>./rect.svg</path><color>00ff00</color><zIndex>1</zIndex></image>
      <image name="hidden"><size>1 1</size><path>./rect.svg</path><visible>false</visible></image>
    </view>"#,
    );
    fs::write(dir.path().join("rect.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="white"/></svg>"#).unwrap();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 640)
        .unwrap();
    assert_eq!(pixels[640 * 360 + 239], 0x07e0);
    assert_eq!(pixels[640 * 360 + 240], 0xf800);
    assert_eq!(pixels[640 * 360 + 399], 0xf800);
    assert_eq!(pixels[640 * 360 + 400], 0x07e0);
}

#[test]
fn slide_preserves_only_incoming_actions_and_stops_scheduling() {
    use retroflux_theme::{Animation, Profile};
    let favorites = Default::default();
    let page = Page::Demo(None, &favorites);
    let mut motion = motion::Motion::default();
    let mut ui = crate::ui::new();
    let mut profile = Profile::default();
    profile
        .animations
        .insert("systemToSystem".into(), Animation::Slide);
    let start = Instant::now();
    let mut scene = |index, ms| {
        let mut canvas = ui.canvas(viewport());
        canvas.target(
            Rect {
                x: 0.,
                y: 0.,
                width: 640.,
                height: 480.,
            },
            Message::Open(index),
            true,
        );
        let layer = canvas.finish();
        motion.compose(
            &mut ui,
            page.key(index),
            &profile,
            layer,
            start + Duration::from_millis(ms),
        )
    };
    assert!(scene(0, 0).1.is_none());
    assert!(scene(1, 1).1.is_some());
    let (frame, tick) = scene(1, 201);
    assert!(tick.is_some());
    assert_eq!(frame.hit_test(20., 20.), None);
    assert_eq!(frame.hit_test(81., 20.), Some(&Message::Open(1)));
    assert_eq!(frame.confirm(), Some(&Message::Open(1)));
    let (frame, tick) = scene(1, 401);
    assert!(tick.is_none());
    assert_eq!(frame.hit_test(20., 20.), Some(&Message::Open(1)));
    let waiting = motion.waiting(viewport()).unwrap();
    assert_eq!(waiting.confirm(), None);
    assert_eq!(waiting.hit_test(81., 20.), None);
    assert!(
        motion
            .waiting(Viewport::new(1280, 720, 480., 1.).unwrap())
            .is_none()
    );
}

#[test]
fn broken_theme_leaves_stock_browser_usable() {
    let dir = fixture("<view name='system'><unsupported name='bad'/></view>");
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Open(0))
    );
    assert!(
        menu.set_theme(&dir.path().join("absent"), Settings::default())
            .is_err()
    );
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Open(1))
    );
}
