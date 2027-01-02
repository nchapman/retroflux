use super::*;

#[test]
fn camera_wraps_retargets_without_a_jump_and_stops_on_time() {
    let cadence = Cadence::default();
    let mut camera = motion::Camera::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let next = |now| cadence.next(start, now);
    assert_eq!(camera.sample(true, 10, 9, start, next(start)), 0.);
    assert!(camera.deadline.is_none());
    assert_eq!(camera.sample(true, 10, 0, start, next(start)), 1.);
    assert_eq!(camera.deadline, Some(start + cadence.interval()));
    assert_eq!(camera.sample(true, 10, 0, at(200), next(at(200))), 0.25);
    assert_eq!(camera.sample(true, 10, 9, at(200), next(at(200))), -0.75);
    assert_eq!(
        camera.sample(true, 10, 9, at(599), next(at(599))).signum(),
        -1.
    );
    assert_eq!(camera.deadline, Some(at(600)));
    assert_eq!(camera.sample(true, 10, 9, at(600), next(at(600))), 0.);
    assert!(camera.deadline.is_none());
    for (systems, len, index) in [(true, 10, 3), (false, 10, 4), (false, 12, 5)] {
        assert_eq!(
            camera.sample(systems, len, index, at(610), next(at(610))),
            0.
        );
        assert!(camera.deadline.is_none());
    }
}

#[test]
fn single_card_keeps_confirm_on_the_incoming_item_and_instant_has_no_timer() {
    for mode in ["animate", "instant"] {
        let dir = fixture(&format!(
            r#"<view name="system"><carousel name="cards">
            <pos>0 0</pos><size>1 1</size><maxItemCount>1</maxItemCount>
            <itemSize>1 1</itemSize><itemTransitions>{mode}</itemTransitions>
        </carousel></view>"#
        ));
        let mut menu = Menu::default();
        menu.set_theme(dir.path(), Settings::default()).unwrap();
        let mut ui = crate::ui::new();
        settle(&mut menu, &mut ui);
        menu.navigate(Movement::Right, false);
        let frame = settle(&mut menu, &mut ui);
        assert_eq!(frame.confirm(), Some(&Message::Open(1)));
        assert_eq!(menu.deadline().is_some(), mode == "animate");
        menu.apply(Message::Settings);
        assert!(menu.deadline().is_none());
    }
}

#[test]
fn carousel_mirrors_artwork_with_falloff_inside_the_primary_clip() {
    let dir = fixture(
        r#"<view name="system"><carousel name="cards">
        <pos>0 0</pos><size>1 1</size><itemSize>0.25 0.25</itemSize><itemScale>1</itemScale>
        <staticImage>./red.svg</staticImage><imageFit>fill</imageFit>
        <reflections>true</reflections><reflectionsOpacity>1</reflectionsOpacity>
        <reflectionsFalloff>1</reflectionsFalloff></carousel></view>"#,
    );
    fs::write(dir.path().join("red.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#).unwrap();
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 640)
        .unwrap();
    let red = |y: usize| pixels[y * 640 + 320] >> 11;
    assert_eq!(red(180), 31);
    assert!(red(250) > red(300) && red(300) > red(350));
    assert_eq!(red(361), 0);
    assert!(menu.deadline().is_none());
}

#[test]
fn a_marquee_started_between_video_fade_ticks_shares_the_presentation_budget() {
    let dir = fixture(
        r#"<view name="gamelist"><textlist name="games"/>
        <video name="movie"><path>./clip.mp4</path><size>0.25 0.25</size><fadeInTime>1</fadeInTime></video>
        <text name="ticker"><size>0.04 0.1</size><text>A long title that must scroll</text>
        <container>true</container><containerType>horizontal</containerType><containerStartDelay>0</containerStartDelay></text>
        </view>"#,
    );
    fs::write(dir.path().join("clip.mp4"), media::preview()).unwrap();
    let mut ui = crate::ui::new();
    for rate in [59_940, 120_000] {
        let mut menu = Menu::default();
        menu.select_demo(0);
        menu.cadence = Cadence::from_millihertz(Some(rate));
        menu.set_theme(dir.path(), Settings::default()).unwrap();
        settle(&mut menu, &mut ui);
        let period = menu.cadence.interval();
        // Keep the same video playing, but restart the marquee on a new row.
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
        let mut theme = menu.theme.take().unwrap();
        let start = theme.deadline.unwrap() + period / 2;
        let mut now = start;
        for _ in 0..6 {
            theme.paint(&mut menu, &mut ui, viewport(), now).unwrap();
            assert!(theme.playback.fade_end.is_some());
            assert!(theme.scroll.as_ref().unwrap().deadline.is_some());
            now = theme.deadline().unwrap();
        }
        assert!(
            now > start + 5 * period && now <= start + 6 * period,
            "six ticks at {rate} mHz only covered {:?}",
            now - start
        );
    }
}

#[test]
fn selected_game_plays_its_local_mp4_alongside_lottie_and_stops_when_hidden() {
    let dir = fixture(
        r#"<view name="system"><textlist name="systems"/></view>
        <view name="gamelist"><textlist name="games"><size>1 0.25</size></textlist>
        <video name="movie"><pos>0.5 0.5</pos><size>0.5 0.5</size><fadeInTime>0</fadeInTime></video>
        <animation name="shape"><path>./green.json</path><pos>0 0.5</pos><size>0.5 0.5</size></animation>
        </view>"#,
    );
    let base = dir.path();
    let root = base.join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    for game in ["A.gb", "B.gb"] {
        fs::write(root.join("gb").join(game), []).unwrap();
    }
    let videos = base.join("ES-DE/downloaded_media/gb/videos");
    fs::create_dir_all(&videos).unwrap();
    fs::write(videos.join("A.mp4"), media::preview()).unwrap();
    fs::write(base.join("green.json"),r#"{"w":20,"h":20,"ip":0,"op":1,"fr":30,"layers":[{"ty":4,"ip":0,"op":1,"ks":{},"shapes":[{"ty":"el","p":{"k":[10,10]},"s":{"k":[16,16]}},{"ty":"fl","c":{"k":[0,1,0,1]},"o":{"k":100}}]}]}"#).unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        base.into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(base, Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(0));
    let mut draw = |menu: &mut Menu| {
        let frame = settle(menu, &mut ui);
        let mut pixels = vec![0; 640 * 480];
        SoftwareRenderer::default()
            .draw(&mut ui, &frame, &mut pixels, 640)
            .unwrap();
        [160, 480].map(|x| pixels[360 * 640 + x])
    };
    let [shape, clip] = draw(&mut menu);
    assert_eq!(shape, 0x07e0);
    assert_eq!(clip, 0xf800);
    assert!(menu.theme.as_ref().unwrap().deadline().is_some());
    menu.set_active(false);
    assert!(menu.theme.as_ref().unwrap().deadline().is_none());
    assert_eq!(draw(&mut menu), [0, 0]);
    menu.set_active(true);
    assert_eq!(draw(&mut menu), [shape, clip]);
    menu.navigate(Movement::List(Navigation::Down), false);
    assert_eq!(draw(&mut menu), [shape, 0]);
    assert!(menu.theme.as_ref().unwrap().deadline().is_none());
}

#[test]
fn hiding_retires_image_demand_without_waiting_for_worker_replies() {
    let dir = fixture("");
    let mut theme = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    theme.assets.begin_frame();
    for i in 0..10 {
        theme.assets.get(
            &dir.path().join(format!("{i}.png")),
            [8, 8],
            u32::MAX,
            false,
        );
    }
    theme.assets.finish_frame();
    assert!(theme.pending());
    theme.hide();
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
}

#[test]
fn suspended_layout_borrows_only_cached_scenes_and_never_polls_a_compile() {
    let dir = fixture(r#"<view name="system"><textlist name="list"/></view>"#);
    let mut menu = Menu::default();
    let mut theme = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    let mut ui = crate::ui::new();
    theme.suspended = true;
    assert!(theme.layout(&mut menu, &mut ui, viewport()).is_none());
    assert!(!theme.scenes.in_flight);
    theme.suspended = false;
    theme.layout(&mut menu, &mut ui, viewport());
    assert!(theme.pending());
    // Explicitly hiding the menu is different from a stock placeholder
    // awaiting its first scene. The worker can finish either way.
    theme.hide();
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
    theme.layout(&mut menu, &mut ui, viewport());
    assert!(theme.pending());
    theme.suspended = true;
    theme.stop();
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
    theme.suspended = false;
    theme.layout(&mut menu, &mut ui, viewport());
    assert!(theme.pending());
}

#[test]
fn invisible_layers_request_neither_images_nor_preview_timers() {
    let dir = fixture(
        r#"<view name="system"><textlist name="list"/>
        <image name="transparent"><opacity>0</opacity><path>./transparent.png</path></image>
        <image name="outside"><pos>1.5 0</pos><size>0.1 0.1</size><path>./outside.png</path></image>
        <video name="outside"><pos>1.5 0</pos><size>0.1 0.1</size><path>./clip.mp4</path>
        <imageType>cover</imageType><defaultImage>./still.png</defaultImage><delay>5</delay></video>
        </view>"#,
    );
    let mut menu = Menu::default();
    let mut theme = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    let mut ui = crate::ui::new();
    theme.layout(&mut menu, &mut ui, viewport());
    let limit = Instant::now() + Duration::from_secs(5);
    while !theme.update() {
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert!(theme.layout(&mut menu, &mut ui, viewport()).is_some());
    assert!(!theme.assets.pending());
    assert_eq!(theme.deadline(), None);
}

#[test]
fn size_picker_borrows_chrome_without_starting_or_following_scene_work() {
    let dir = fixture(r#"<view name="system"><textlist name="list"/><clock name="time"/></view>"#);
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    menu.apply(Message::Sizes);
    assert_eq!(
        menu.layout(&mut ui, viewport()).confirm(),
        Some(&Message::Zoom(100))
    );
    let theme = menu.theme.as_ref().unwrap();
    assert!(!theme.scenes.in_flight);
    menu.apply(Message::Back);
    menu.layout(&mut ui, viewport());
    assert!(menu.theme.as_ref().unwrap().pending());
    menu.apply(Message::Sizes);
    menu.layout(&mut ui, viewport());
    let theme = menu.theme.as_ref().unwrap();
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
    menu.apply(Message::Back);
    settle(&mut menu, &mut ui);
    menu.apply(Message::Sizes);
    menu.layout(&mut ui, viewport());
    assert_eq!(menu.theme.as_ref().unwrap().deadline(), None);
}

#[test]
fn suspended_borrow_neither_reattaches_a_batch_nor_invalidates_cached_scenes() {
    let dir = fixture(r#"<view name="system"><textlist name="list"/></view>"#);
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    menu.layout(&mut ui, viewport());
    menu.set_active(false);
    menu.layout(&mut ui, viewport());
    menu.set_active(true);
    assert!(!menu.theme.as_ref().unwrap().pending());
    settle(&mut menu, &mut ui);
    menu.set_active(false);
    menu.layout(&mut ui, Viewport::new(1280, 720, 480., 1.).unwrap());
    menu.set_active(true);
    menu.layout(&mut ui, viewport());
    assert!(!menu.theme.as_ref().unwrap().pending());
}

#[test]
fn menu_only_clock_does_not_schedule_browser_ticks() {
    let dir = fixture(
        r#"<view name="system"><textlist name="list"/><clock name="time"><scope>menu</scope></clock></view>"#,
    );
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    assert_eq!(menu.theme.as_ref().unwrap().deadline(), None);
}

#[test]
fn cached_view_does_not_poll_a_detached_compile() {
    let dir = fixture(r#"<view name="system"><textlist name="list"/></view>"#);
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Open(0));
    menu.layout(&mut ui, viewport());
    assert!(menu.theme.as_ref().unwrap().pending());
    menu.apply(Message::Back);
    menu.layout(&mut ui, viewport());
    let theme = menu.theme.as_ref().unwrap();
    assert!(theme.scenes.in_flight);
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
}

#[test]
fn rejected_primary_discards_staged_assets_tracks_and_neighbor_scenes() {
    let dir = fixture(
        r#"<view name="system"><grid name="list"><pos>2 2</pos><size>1 1</size></grid>
        <image name="still"><path>./image.png</path></image>
        <video name="preview"><path>./clip.mp4</path><size>0.5 0.5</size></video>
        </view>"#,
    );
    let mut menu = Menu::default();
    let mut theme = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    let mut ui = crate::ui::new();
    assert!(theme.layout(&mut menu, &mut ui, viewport()).is_none());
    let limit = Instant::now() + Duration::from_secs(5);
    while !theme.update() {
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert!(theme.layout(&mut menu, &mut ui, viewport()).is_none());
    assert!(!theme.scenes.in_flight);
    assert!(!theme.pending());
    assert_eq!(theme.deadline(), None);
}
