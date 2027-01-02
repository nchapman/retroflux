use super::*;
use crate::cadence::Cadence;
use crate::menu::{EXTENSIONS, Library};
use retroflux_ui::SoftwareRenderer;
use std::fs;

impl Page<'_> {
    pub(super) fn key(&self, index: usize) -> data::Key {
        self.scene_key(index).expect("fixture row is loaded")
    }
}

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

#[test]
fn slow_worker_backs_off_without_delaying_motion_or_the_next_request() {
    let dir = fixture("");
    let mut runtime = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    runtime.scenes.in_flight = true;
    runtime
        .scenes
        .get(&Page::Demo(None, &Default::default()).key(0));
    let mut elapsed = Duration::ZERO;
    let mut wakes = 0;
    while elapsed < Duration::from_secs(1) {
        elapsed += runtime.worker_poll.delay();
        wakes += 1;
        runtime.update();
    }
    assert!((33..=37).contains(&wakes), "{wakes} wakes");
    let tick = Instant::now() + Duration::from_millis(8);
    runtime.deadline = Some(tick);
    assert_eq!(runtime.deadline(), Some(tick));
    runtime.scenes.in_flight = false;
    runtime.update();
    assert_eq!(runtime.worker_poll.delay(), Duration::from_millis(5));
}

#[test]
fn replacing_the_host_replays_pending_work_and_survives_a_variant_change() {
    let dir = fixture(r#"<view name="system"><grid name="systems"/></view>"#);
    fs::write(
        dir.path().join("capabilities.xml"),
        r#"<themeCapabilities>
        <variant name="first"/><variant name="second"/></themeCapabilities>"#,
    )
    .unwrap();
    let mut runtime = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    let page = Page::Demo(None, &Default::default());
    let key = page.key(0);
    let submit = |runtime: &mut Runtime| {
        runtime.scenes.begin(1., 0);
        assert!(runtime.scenes.get(&key).is_none());
        runtime.scenes.submit(&page, &key, None);
        assert!(runtime.pending());
    };
    let connect = |runtime: &mut Runtime| {
        let (tx, rx) = std::sync::mpsc::channel();
        runtime.set_waker(Arc::new(move || {
            let _ = tx.send(());
        }));
        rx
    };
    submit(&mut runtime);
    assert!(runtime.deadline().is_some());
    let old = connect(&mut runtime);
    let timeout = Duration::from_secs(5);
    old.recv_timeout(timeout).unwrap();
    let current = connect(&mut runtime);
    current.recv_timeout(timeout).unwrap();
    assert_eq!(runtime.deadline(), None);
    assert!(runtime.update());
    runtime.choose(0, 1).unwrap();
    submit(&mut runtime);
    assert_eq!(runtime.deadline(), None);
    current.recv_timeout(timeout).unwrap();
    assert!(runtime.update());
    assert!(!runtime.pending());
    assert!(old.try_recv().is_err());
    let worker = runtime.host.wake.clone();
    drop(runtime);
    assert!(!worker.connected());
}

#[test]
fn failed_image_decodes_wake_and_drain_without_a_timer_or_redraw() {
    let dir = fixture("");
    let mut runtime = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    runtime.set_waker(Arc::new(move || {
        let _ = tx.send(());
    }));
    runtime.assets.begin_frame();
    for i in 0..12 {
        runtime.assets.get(
            &dir.path().join(format!("missing{i}.png")),
            [10, 10],
            u32::MAX,
            false,
        );
    }
    runtime.assets.finish_frame();
    assert!(runtime.pending());
    while runtime.pending() {
        assert_eq!(runtime.deadline(), None);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!runtime.update());
    }
}

fn viewport() -> Viewport {
    Viewport::new(640, 480, 480., 1.).unwrap()
}

fn settle(menu: &mut Menu, ui: &mut Ui) -> Frame<Message> {
    settle_at(menu, ui, viewport())
}

fn settle_at(menu: &mut Menu, ui: &mut Ui, target: Viewport) -> Frame<Message> {
    let mut frame = menu.layout(ui, target);
    let deadline = Instant::now() + Duration::from_secs(5);
    while menu.loading() {
        assert!(Instant::now() < deadline, "theme or library didn't settle");
        if menu.update() {
            frame = menu.layout(ui, target);
        } else {
            std::thread::yield_now();
        }
    }
    frame
}

mod carousel;
mod compatibility;
mod motion_and_media;
mod rendering;
mod windowed_root;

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
    let last = crate::menu::SYSTEMS.len() - 1;
    assert_eq!(open, Message::Open(last));
    menu.apply(open);
    let grid = settle(&mut menu, &mut ui);
    assert_eq!(grid.hit_test(161., 125.), Some(&Message::Favorite(last, 5)));
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert!(menu.navigate(Movement::Right, false));
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Favorite(last, 5))
    );
    menu.apply(Message::Sizes);
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Zoom(100))
    );
    menu.apply(Message::Back);
    assert_eq!(
        settle(&mut menu, &mut ui).confirm(),
        Some(&Message::Favorite(last, 5))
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
    let folder = root.join("gb/Puzzles");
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
fn battery_fallback_shows_charge_without_an_icon_and_hides_without_a_reading() {
    let dir = fixture(
        r#"<view name="system"><textlist name="list"><size>1 0.25</size></textlist>
        <systemstatus name="power"><entries>battery</entries><pos>0.5 0.5</pos>
        <origin>0 0</origin><height>0.1</height><color>ffffff</color>
        </systemstatus></view>"#,
    );
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    for (percent, charging, expected) in [
        (Some(50), false, [0xffff, 0]),
        (Some(100), false, [0xffff; 2]),
        (Some(100), true, [0; 2]),
        (None, false, [0; 2]),
    ] {
        menu.power.battery = percent.map(|percent| crate::menu::Battery { percent, charging });
        let frame = settle(&mut menu, &mut ui);
        let mut pixels = vec![0; 640 * 480];
        SoftwareRenderer::default()
            .draw(&mut ui, &frame, &mut pixels, 640)
            .unwrap();
        // Sample the left and right halves inside the outline, away from the percentage label.
        assert_eq!([335, 365].map(|x| pixels[264 * 640 + x]), expected);
        if charging {
            // The plus sign replaces the fill, not the outline.
            assert_eq!(pixels[264 * 640 + 322], 0xffff);
            assert!(
                pixels.as_chunks::<640>().0[254..274]
                    .iter()
                    .any(|row| row[340..360].iter().any(|&pixel| pixel != 0))
            );
        }
    }
}

#[test]
fn malformed_clock_format_still_draws_text_inside_the_padded_panel() {
    let dir = fixture(
        r#"<view name="system"><textlist name="list"><size>1 0.25</size></textlist>
        <clock name="time"><pos>0.5 0.5</pos><size>0.25 0.1</size><format>%</format>
        <horizontalAlignment>center</horizontalAlignment><verticalAlignment>bottom</verticalAlignment>
        <backgroundColor>ff0000</backgroundColor><backgroundHorizontalPadding>0.05 0</backgroundHorizontalPadding>
        <color>ffffff</color></clock></view>"#,
    );
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 640)
        .unwrap();
    assert_eq!(pixels[264 * 640 + 287], 0);
    assert_eq!(pixels[264 * 640 + 288], 0xf800);
    assert!(
        pixels.as_chunks::<640>().0[270..288]
            .iter()
            .any(|row| row[360..440].iter().any(|pixel| pixel & 0x07e0 != 0))
    );
}

#[test]
fn video_still_uses_its_own_max_size_before_video_geometry() {
    let dir = fixture(
        r#"<view name="system">
        <textlist name="list"><pos>0 0</pos><size>1 0.25</size></textlist>
        <video name="preview"><pos>0.5 0.5</pos><origin>0.5 0.5</origin>
        <imageMaxSize>0.25 0.25</imageMaxSize><size>1 1</size><defaultImage>./box.svg</defaultImage></video>
        </view>"#,
    );
    fs::write(dir.path().join("box.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#).unwrap();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 640)
        .unwrap();
    assert_eq!(pixels[640 * 240 + 320], 0xf800);
    assert_eq!(pixels[640 * 199 + 320], 0);
    assert_eq!(pixels[640 * 240 + 400], 0);
}

#[test]
fn fade_sleeps_while_black_and_finishes_on_time_between_ticks() {
    use retroflux_theme::{Animation, Profile};
    let favorites = Default::default();
    let key = Page::Demo(None, &favorites).key(0);
    let mut motion = motion::Motion::default();
    let mut ui = crate::ui::new();
    let mut profile = Profile::default();
    profile
        .animations
        .insert("startupToSystem".into(), Animation::Fade);
    let cadence = Cadence::from_millihertz(Some(59_940));
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut tick = |ms| {
        let frame = ui.canvas(viewport()).finish();
        motion
            .compose(
                &mut ui,
                key.clone(),
                &profile,
                frame,
                at(ms),
                cadence.next(start, at(ms)),
            )
            .1
    };
    assert_eq!(tick(0), Some(start + cadence.interval()));
    assert_eq!(tick(119), Some(at(120)));
    assert_eq!(tick(120), Some(at(320)));
    assert_eq!(tick(320), Some(start + cadence.interval() * 20));
    assert_eq!(tick(439), Some(at(440)));
    assert_eq!(tick(440), None);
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
    let cadence = Cadence::from_millihertz(Some(120_000));
    let origin = start + Duration::from_millis(1);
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
            cadence.next(origin, start + Duration::from_millis(ms)),
        )
    };
    assert!(scene(0, 0).1.is_none());
    let first = origin + cadence.interval();
    assert_eq!(scene(1, 1).1, Some(first));
    assert_eq!(scene(1, 7).1, Some(first));
    let (frame, tick) = scene(1, 201);
    assert_eq!(
        tick,
        Some(cadence.next(origin, start + Duration::from_millis(201)))
    );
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
        Some(&Message::Open(3))
    );
}

#[test]
fn collection_bindings_share_source_metadata_and_favorite_changes() {
    let dir = fixture(r#"<view name="system,gamelist"><textlist name="default"/></view>"#);
    let data = dir.path().join("custom-data");
    let root = dir.path().join("roms");
    fs::create_dir_all(root.join("astrocde")).unwrap();
    fs::write(root.join("astrocde/Actual.7z"), []).unwrap();
    fs::create_dir_all(data.join("gamelists/astrocde")).unwrap();
    fs::write(
        data.join("gamelists/astrocde/gamelist.xml"),
        "<gameList><game><path>./Actual.7z</path><name>Stars</name><desc>Look up</desc>
        <developer>Studio</developer><favorite>true</favorite><rating>0.7</rating>
        <playtime>7500</playtime><kidgame>true</kidgame></game></gameList>",
    )
    .unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: retroflux_browser::ListingOptions {
                data_dir: Some(data),
            },
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    let page = Page::library(menu.browser.as_ref().unwrap()).unwrap();
    assert_eq!(page.key(0).id, "recent");
    let key = page.key(1);
    assert_eq!(key.id, "astrocde");
    assert_eq!(key.theme, "astrocade");
    assert_eq!(key.name, "Bally Astrocade");
    menu.apply(Message::Browse(2));
    settle(&mut menu, &mut ui);
    let page = Page::library(menu.browser.as_ref().unwrap()).unwrap();
    let key = page.key(0);
    assert_eq!(key.theme, "auto-favorites");
    assert_eq!(
        page.survey()
            .unwrap()
            .run(&[], true)
            .unwrap()
            .counts
            .unwrap()
            .favorites,
        1
    );
    for (field, value) in [
        ("name", "Stars"),
        ("physicalName", "Actual"),
        ("physicalNameExtension", "Actual.7z"),
        ("systemName", "favorites"),
        ("sourceSystemName", "astrocde"),
        ("sourceSystemFullname", "Bally Astrocade"),
        ("description", "Look up"),
        ("developer", "Studio"),
        ("rating", "3.5"),
        ("playtime", "2 hours"),
        ("favorite", "yes"),
        ("kidgame", "yes"),
        ("broken", "no"),
    ] {
        assert_eq!(
            page.binding(&key, 0, field).as_deref(),
            Some(value),
            "{field}"
        );
    }
    menu.apply(Message::ToggleFavorite);
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(1));
    settle(&mut menu, &mut ui);
    let page = Page::library(menu.browser.as_ref().unwrap()).unwrap();
    assert_eq!(page.favorite(0), Some(false));
    assert!(!page.metadata(0).unwrap().flag("favorite"));
}

#[test]
fn named_playlist_uses_its_own_view_and_refreshes_counts_after_a_save() {
    let dir = fixture(r#"<view name="system,gamelist"><textlist name="default"/></view>"#);
    let root = dir.path().join("roms");
    let lists = dir.path().join("ES-DE/collections");
    let custom = dir.path().join("weekend");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::create_dir_all(&custom).unwrap();
    fs::create_dir_all(&lists).unwrap();
    fs::write(
        custom.join("theme.xml"),
        r#"<theme><view name="gamelist">
        <textlist name="games"><pos>0.5 0</pos><size>0.5 1</size></textlist>
        <gamelistinfo name="counts"/></view></theme>"#,
    )
    .unwrap();
    fs::write(lists.join("custom-Weekend.cfg"), "%ROMPATH%/gb/A.gb\n").unwrap();
    fs::write(root.join("gb/A.gb"), []).unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    for favorites in 0..=1 {
        if favorites == 1 {
            menu.apply(Message::ToggleFavorite);
        }
        let frame = settle(&mut menu, &mut ui);
        assert_eq!(frame.hit_test(10., 15.), None);
        assert_eq!(frame.hit_test(400., 15.), Some(&Message::Browse(0)));
        let key = Page::library(menu.browser.as_ref().unwrap())
            .unwrap()
            .key(0);
        let scenes = &mut menu.theme.as_mut().unwrap().scenes;
        let counts = scenes.get(&key).unwrap().counts.unwrap();
        assert_eq!((counts.games, counts.favorites), (1, favorites));
    }
}

fn media_variant() -> tempfile::TempDir {
    let dir = fixture(
        r#"<view name="system"><textlist name="systems"/></view>
        <variant name="art"><view name="gamelist"><textlist name="games">
        <pos>0.5 0</pos><size>0.5 1</size></textlist></view></variant>
        <variant name="plain"><view name="gamelist"><textlist name="games"/></view></variant>"#,
    );
    fs::write(
        dir.path().join("capabilities.xml"),
        r#"<themeCapabilities>
        <variant name="art"><override><trigger>noMedia</trigger><mediaType>cover</mediaType>
        <useVariant>plain</useVariant></override></variant><variant name="plain"/>
        </themeCapabilities>"#,
    )
    .unwrap();
    dir
}

#[test]
fn offscreen_artwork_replaces_the_visible_no_media_variant_without_input() {
    let dir = media_variant();
    let root = dir.path().join("roms");
    let media = dir.path().join("ES-DE/downloaded_media/gb/covers");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::create_dir_all(&media).unwrap();
    for i in 0..50 {
        fs::write(root.join(format!("gb/{i:02}.gb")), []).unwrap();
    }
    let mut menu = Menu::with_storage(
        Library {
            root: root.clone(),
            options: Default::default(),
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    let mut ui = crate::ui::new();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    menu.set_waker(std::sync::Arc::new(|| {}));
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    let frame = settle(&mut menu, &mut ui);
    assert!(frame.hit_test(10., 60.).is_some());
    assert!(!menu.visible_rows.contains(&49));

    fs::write(media.join("49.png"), []).unwrap();
    menu.theme
        .as_mut()
        .unwrap()
        .metadata_changed(&[root.join("gb/49.gb")]);
    assert!(
        menu.update(),
        "must request a redraw before the next layout"
    );
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(frame.hit_test(10., 60.), None);
    assert!(frame.hit_test(500., 60.).is_some());
}

#[test]
fn media_override_ignores_orphans_and_games_outside_the_collection() {
    let dir = media_variant();
    let root = dir.path().join("roms");
    let media = dir.path().join("ES-DE/downloaded_media/gb/covers");
    let lists = dir.path().join("ES-DE/collections");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::create_dir_all(&media).unwrap();
    fs::create_dir_all(&lists).unwrap();
    fs::write(lists.join("custom-Small.cfg"), "%ROMPATH%/gb/A.gb\n").unwrap();
    fs::write(root.join("gb/A.gb"), []).unwrap();
    fs::write(media.join("B.png"), []).unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root: root.clone(),
            options: Default::default(),
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(1));
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(
        frame.hit_test(10., 60.),
        Some(&Message::Browse(0)),
        "orphan"
    );
    fs::write(root.join("gb/B.gb"), []).unwrap();
    menu.apply(Message::Back);
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(
        frame.hit_test(10., 60.),
        Some(&Message::Browse(0)),
        "not in list"
    );
    fs::write(media.join("A.png"), []).unwrap();
    menu.theme
        .as_mut()
        .unwrap()
        .metadata_changed(&[root.join("gb/A.gb")]);
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(
        frame.hit_test(10., 60.),
        None,
        "new artwork changes the variant"
    );
    assert_eq!(frame.hit_test(500., 10.), Some(&Message::Browse(0)));
}

#[test]
fn nested_media_selects_the_variant_and_renders_half_stars_and_badges() {
    let dir = fixture(
        r#"
        <view name="system"><textlist name="systems"/></view>
        <variant name="art"><view name="gamelist">
            <textlist name="games"><pos>0.5 0</pos><size>0.5 1</size></textlist>
            <image name="art"><size>0.25 0.25</size><imageType>miximage,cover</imageType></image>
            <rating name="stars"><pos>0 0.5</pos><size>0 0.1</size>
                <filledPath>./red.svg</filledPath><unfilledPath>./green.svg</unfilledPath></rating>
            <badges name="badges"><pos>0 0.75</pos><size>0.3 0.1</size>
                <itemsPerLine>3</itemsPerLine><slots>broken,completed manual</slots>
                <customBadgeIcon badge="completed">./green.svg</customBadgeIcon>
                <customBadgeIcon badge="manual">./red.svg</customBadgeIcon>
            </badges>
        </view></variant>
        <variant name="plain"><view name="gamelist"><textlist name="games"/></view></variant>"#,
    );
    fs::write(
        dir.path().join("capabilities.xml"),
        r#"<themeCapabilities>
        <variant name="art"><override><trigger>noMedia</trigger><mediaType>cover</mediaType>
        <useVariant>plain</useVariant></override></variant><variant name="plain"/>
        </themeCapabilities>"#,
    )
    .unwrap();
    for (name, fill) in [("red", "red"), ("green", "lime")] {
        fs::write(dir.path().join(format!("{name}.svg")), format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="{fill}"/></svg>"#)).unwrap();
    }
    let root = dir.path().join("roms");
    let data = dir.path().join("ES-DE");
    let media = data.join("downloaded_media/gb");
    fs::create_dir_all(root.join("gb/Series")).unwrap();
    fs::write(root.join("gb/Series/Actual.gb"), []).unwrap();
    fs::create_dir_all(data.join("gamelists/gb")).unwrap();
    fs::write(
        data.join("gamelists/gb/gamelist.xml"),
        "<gameList><folder><path>./Series</path><name>Set</name><favorite>true</favorite></folder>
        <game><path>./Series/Actual.gb</path><name>Stars</name><rating>0.7</rating>
        <completed>true</completed></game></gameList>",
    )
    .unwrap();
    fs::create_dir_all(media.join("covers/Series")).unwrap();
    fs::create_dir_all(media.join("manuals/Series")).unwrap();
    fs::write(media.join("manuals/Series/Actual.pdf"), b"%PDF").unwrap();
    let file = fs::File::create(media.join("covers/Series/Actual.png")).unwrap();
    let mut png = png::Encoder::new(file, 1, 1);
    png.set_color(png::ColorType::Rgb);
    png.write_header()
        .unwrap()
        .write_image_data(&[0, 0, 255])
        .unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(1));
    settle(&mut menu, &mut ui);
    let page = Page::library(menu.browser.as_ref().unwrap()).unwrap();
    assert_eq!(page.name(0), "Set");
    assert_eq!(page.favorite(0), Some(true));
    menu.apply(Message::Browse(0));
    let frame = settle(&mut menu, &mut ui);
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 640)
        .unwrap();
    assert_eq!(pixels[640 * 60 + 80], 0x001f);
    assert_eq!(pixels[640 * 264 + 167], 0xf800);
    assert_eq!(pixels[640 * 264 + 168], 0x07e0);
    assert_eq!(pixels[640 * 384 + 24], 0x07e0);
    assert_eq!(pixels[640 * 384 + 72], 0xf800);

    // Explicit host availability takes priority over probing downloaded_media.
    menu.set_theme(
        dir.path(),
        Settings {
            available_media: Some(Vec::new()),
            ..Default::default()
        },
    )
    .unwrap();
    let plain = settle(&mut menu, &mut ui);
    assert_eq!(frame.hit_test(10., 60.), None);
    assert_eq!(plain.hit_test(10., 60.), Some(&Message::Browse(0)));
}

#[test]
fn grid_image_and_video_still_use_derived_folder_and_game_art() {
    let dir = fixture(
        r#"
        <view name="system"><textlist name="systems"/></view>
        <view name="gamelist">
            <grid name="games"><pos>0 0</pos><size>0.5 1</size><itemSize>0.25 0.25</itemSize><itemScale>1</itemScale><imageType>image</imageType></grid>
            <image name="art"><pos>0.5 0</pos><size>0.25 0.25</size><imageType>image,cover</imageType></image>
            <video name="preview"><pos>0.5 0.5</pos><imageSize>0.25 0.25</imageSize><imageType>image</imageType></video>
        </view>"#,
    );
    let root = dir.path().join("roms");
    fs::create_dir_all(root.join("gb/Series 1.2")).unwrap();
    fs::write(root.join("gb/Series 1.2/Actual.gb"), []).unwrap();
    let media = dir.path().join("ES-DE/downloaded_media/gb");
    for (path, color) in [
        ("screenshots/Series 1.2.png", [255, 0, 0]),
        ("screenshots/Series 1.png", [0, 255, 0]),
        ("covers/Series 1.2.png", [0, 255, 0]),
        ("titlescreens/Series 1.2/Actual.png", [0, 0, 255]),
    ] {
        let path = media.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut png = png::Encoder::new(fs::File::create(path).unwrap(), 1, 1);
        png.set_color(png::ColorType::Rgb);
        png.write_header()
            .unwrap()
            .write_image_data(&color)
            .unwrap();
    }
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        dir.path().into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    for expected in [0xf800, 0x001f] {
        menu.apply(Message::Browse(0));
        let frame = settle(&mut menu, &mut ui);
        let mut pixels = vec![0; 640 * 480];
        SoftwareRenderer::default()
            .draw(&mut ui, &frame, &mut pixels, 640)
            .unwrap();
        for (x, y) in [(80, 60), (400, 60), (400, 300)] {
            assert_eq!(pixels[640 * y + x], expected, "at {x},{y}");
        }
    }
}

#[test]
fn indexed_clean_grid_and_carousel_share_logical_targets_and_never_launch_placeholders() {
    use crate::environment::catalog::{Mode, Policy};
    use retroflux_browser::Listing;
    use retroflux_library::Catalog;
    for primary in [
        "",
        r#"<grid name="games"><pos>0 0</pos><size>1 1</size><itemSize>0.125 0.125</itemSize><itemScale>1</itemScale></grid>"#,
        r#"<carousel name="games"><pos>0 0</pos><size>1 1</size><maxItemCount>3</maxItemCount><itemSize>0.2 0.2</itemSize></carousel>"#,
    ] {
        let dir = fixture(&format!(r#"<view name="gamelist">{primary}</view>"#));
        let root = dir.path().join("roms");
        let state = dir.path().join("state");
        fs::create_dir(&state).unwrap();
        fs::create_dir(dir.path().join("ES-DE")).unwrap();
        fs::create_dir_all(root.join("gb")).unwrap();
        for i in 0..200 {
            fs::write(root.join(format!("gb/Game {i:03}.gb")), []).unwrap();
        }
        let catalog = Catalog::open_working(root.clone(), Default::default(), &state).unwrap();
        let policy = Policy::new(Mode::RequestLaunch, []);
        catalog.index_all_games(policy.extensions()).unwrap();
        let mut menu = Menu::indexed(catalog.clone(), dir.path().into(), &policy).unwrap();
        if !primary.is_empty() {
            menu.set_theme(dir.path(), Settings::default()).unwrap();
        }
        let mut ui = crate::ui::new();
        settle(&mut menu, &mut ui);
        menu.apply(Message::Browse(1));
        let frame = settle(&mut menu, &mut ui);
        assert_eq!(frame.confirm(), Some(&Message::Browse(0)));
        let listing = menu.browser.as_ref().unwrap().listing();
        assert!(matches!(listing, Listing::Window(_)));
        assert!(listing.get(100).is_none());
        assert!(menu.visible_rows.iter().all(|&i| listing.get(i).is_some()));
        if primary.contains("carousel") {
            assert!(menu.visible_rows.contains(&199));
        } else if primary.contains("grid") {
            assert!(menu.visible_rows.contains(&40));
        }
        assert!(menu.navigate(Movement::List(Navigation::Last), false));
        let pending = if !primary.contains("carousel") {
            assert!(!menu.playable());
            assert!(menu.apply(Message::Browse(199)).is_none());
            menu.layout(&mut ui, viewport()).confirm().copied()
        } else {
            None
        };
        let frame = settle(&mut menu, &mut ui);
        if let Some(pending) = pending {
            assert!(
                menu.apply(pending).is_none(),
                "a placeholder must stay inert after the row arrives"
            );
        }
        assert_eq!(frame.confirm(), Some(&Message::Browse(199)));
        assert!(menu.playable());
        assert_eq!(
            menu.apply(*frame.confirm().unwrap()).unwrap().path,
            root.join("gb/Game 199.gb")
        );
        menu.apply(Message::Details);
        settle(&mut menu, &mut ui);
        assert_eq!(
            menu.browser.as_ref().unwrap().details().unwrap().name,
            "Game 199"
        );
        menu.apply(Message::Back);
        menu.apply(Message::Back);
        assert_eq!(
            settle(&mut menu, &mut ui).confirm(),
            Some(&Message::Browse(1))
        );
    }
}

#[test]
fn metadata_rows_follow_clipped_primary_geometry_not_stacking_order() {
    for (primary, expected) in [
        (
            r#"<textlist name="games"><pos>0 0</pos><size>1 0.4</size><fontSize>0.1</fontSize><lineSpacing>1</lineSpacing></textlist>"#,
            vec![0, 1, 2, 3],
        ),
        (
            r#"<grid name="games"><pos>0 0</pos><size>1 0.4</size><itemSize>0.25 0.25</itemSize><itemScale>1</itemScale><fractionalRows>true</fractionalRows></grid>"#,
            (0..8).collect(),
        ),
        (
            r#"<carousel name="games"><pos>0 0</pos><size>1 1</size><maxItemCount>3</maxItemCount><itemSize>0.2 0.2</itemSize><itemStacking>descending</itemStacking></carousel>"#,
            vec![0, 1, 19],
        ),
    ] {
        let dir = fixture(&format!(r#"<view name="gamelist">{primary}</view>"#));
        let root = dir.path().join("roms");
        fs::create_dir_all(root.join("gb")).unwrap();
        for n in 0..20 {
            fs::write(root.join(format!("gb/{n:02}.gb")), []).unwrap();
        }
        let mut menu = Menu::with_storage(
            Library {
                root,
                options: Default::default(),
            },
            dir.path().into(),
            true,
            EXTENSIONS,
        );
        menu.set_theme(dir.path(), Settings::default()).unwrap();
        let mut ui = crate::ui::new();
        let frame = settle(&mut menu, &mut ui);
        menu.apply(*frame.confirm().unwrap());
        settle(&mut menu, &mut ui);
        assert_eq!(menu.visible_rows, expected, "{primary}");
        menu.apply(Message::Settings);
        menu.layout(&mut ui, viewport());
        assert!(menu.visible_rows.is_empty());
    }
}
