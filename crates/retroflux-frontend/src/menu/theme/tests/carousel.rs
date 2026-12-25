use super::*;

#[test]
fn repeated_steps_retarget_from_the_visible_position() {
    let cadence = Cadence::default();
    let mut camera = motion::Camera::default();
    let start = Instant::now();
    camera.sample(true, 20, 0, start, start + cadence.interval());
    for i in 1..=10 {
        let now = start + Duration::from_millis(i as u64 * 50);
        let before = camera.sample(true, 20, i - 1, now, now + cadence.interval());
        let after = camera.sample(true, 20, i, now, now + cadence.interval());
        assert!(
            (after - before - 1.).abs() < 1e-5,
            "step {i}: {before} → {after}"
        );
    }
    assert_eq!(
        camera.sample(
            true,
            20,
            10,
            start + Duration::from_secs(1),
            start + Duration::from_secs(1) + cadence.interval()
        ),
        0.
    );
    assert!(camera.deadline.is_none());
}

#[test]
fn two_entries_wrap_in_the_requested_direction() {
    let dir = fixture("");
    let mut runtime = Runtime::new(dir.path(), Settings::default(), None).unwrap();
    runtime.navigation = NavigationMode::Carousel;
    let mut cursor = ListState::default();
    cursor.fit(2, 2);
    let mut now = Instant::now();
    let cadence = Cadence::default();
    runtime
        .camera
        .sample(true, 2, 0, now, now + cadence.interval());
    for (movement, expected) in [
        (Movement::Left, -1.),
        (Movement::Left, -1.),
        (Movement::Right, 1.),
        (Movement::Right, 1.),
    ] {
        now += Duration::from_millis(500);
        assert_eq!(runtime.navigate(&mut cursor, movement, false), Some(true));
        let index = cursor.selected().unwrap();
        assert_eq!(
            runtime
                .camera
                .sample(true, 2, index, now, now + cadence.interval()),
            expected
        );
    }
    // Two events may arrive before the host lays out another frame.
    for _ in 0..2 {
        assert_eq!(
            runtime.navigate(&mut cursor, Movement::Right, false),
            Some(true)
        );
    }
    now += Duration::from_millis(500);
    assert_eq!(cursor.selected(), Some(0));
    assert_eq!(
        runtime
            .camera
            .sample(true, 2, 0, now, now + cadence.interval()),
        2.
    );
}

#[test]
fn early_asset_redraws_and_late_frames_keep_the_camera_cadence() {
    let start = Instant::now();
    for (rate, ticks) in [
        (60_000, [1, 2, 6]),
        (120_000, [1, 3, 11]),
        (59_940, [1, 2, 6]),
    ] {
        let cadence = Cadence::from_millihertz(Some(rate));
        let mut camera = motion::Camera::default();
        camera.sample(true, 10, 0, start, start + cadence.interval());
        camera.sample(true, 10, 1, start, start + cadence.interval());
        for (elapsed, tick) in [6, 19, 87].into_iter().zip(ticks) {
            let now = start + Duration::from_millis(elapsed);
            camera.sample(true, 10, 1, now, cadence.next(start, now));
            assert_eq!(camera.deadline, Some(start + cadence.interval() * tick));
        }
    }
}

// Like Art Book Next d772d07, a transparent parallelogram, not a drawn line,
// defines the gap between adjacent cards. Compare every visible row with
// the initial frame, including the full pitch at the end of the step.
#[test]
fn diagonal_cards_move_as_a_rigid_strip() {
    for (w, h, count) in [(320, 240, 4.15_f32), (640, 480, 4.15), (960, 540, 5.5)] {
        let dir = fixture(&format!(
            r#"<view name="system"><carousel name="strips">
            <pos>0 0</pos><size>1 1</size><itemSize>1 1</itemSize><itemScale>1</itemScale>
            <maxItemCount>{count}</maxItemCount><unfocusedItemOpacity>1</unfocusedItemOpacity>
            <staticImage>./strip.svg</staticImage></carousel></view>"#
        ));
        fs::write(
            dir.path().join("strip.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="454" height="1080">
                <path d="M113 0H453L341 1080H1Z" fill="white"/>
            </svg>"#,
        )
        .unwrap();
        let mut menu = Menu::default();
        menu.set_theme(dir.path(), Settings::default()).unwrap();
        let mut ui = crate::ui::new();
        let viewport = Viewport::new(w, h, 480., 1.).unwrap();
        settle_at(&mut menu, &mut ui, viewport);
        menu.cadence = Cadence::from_millihertz(Some(120_000));
        assert!(menu.navigate(Movement::Right, false));
        let mut theme = menu.theme.take().unwrap();
        let mut renderer = SoftwareRenderer::default();
        let mut pixels = vec![0; (w * h) as usize];
        let start = Instant::now();
        let mut initial = Vec::new();
        for ms in [0, 17, 33, 67, 100, 150, 200, 250, 300, 375, 400] {
            let now = start + Duration::from_millis(ms);
            let frame = theme.paint(&mut menu, &mut ui, viewport, now).unwrap();
            renderer
                .draw(&mut ui, &frame, &mut pixels, w as usize)
                .unwrap();
            if ms == 0 {
                assert_eq!(theme.deadline, Some(start + menu.cadence.interval()));
                assert!(pixels.contains(&0) && pixels.contains(&0xffff));
                initial.extend_from_slice(&pixels);
            } else {
                let pitch = (w as f32 / count).round();
                let remaining = pitch * (1. - ms as f32 / 400.).powi(2);
                let dx = (pitch - remaining.round()) as usize;
                for (y, (row, first)) in pixels
                    .chunks_exact(w as usize)
                    .zip(initial.chunks_exact(w as usize))
                    .enumerate()
                {
                    assert!(
                        row[..row.len() - dx] == first[dx..],
                        "non-rigid translation at {w}×{h}, {ms}ms, row {y}"
                    );
                }
            }
        }
    }
}

#[test]
fn pending_scene_preserves_navigation_only_within_the_same_list() {
    let dir = fixture(
        r#"
        <view name="system"><carousel name="systems"><size>1 1</size></carousel></view>
        <view name="gamelist"><grid name="games"><size>1 1</size><itemSize>0.25 0.25</itemSize><itemScale>1</itemScale></grid></view>"#,
    );
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    // Force a cache miss without racing the worker or changing the viewport.
    menu.theme.as_mut().unwrap().scenes.begin(0., 0);
    menu.layout(&mut ui, viewport());
    assert!(menu.navigate(Movement::Right, true));
    assert_eq!(menu.systems.selected(), Some(1));
    settle(&mut menu, &mut ui);
    menu.apply(Message::Open(1));
    menu.layout(&mut ui, viewport());
    assert!(matches!(
        menu.theme.as_ref().unwrap().navigation,
        NavigationMode::List
    ));
    settle(&mut menu, &mut ui);
    menu.theme.as_mut().unwrap().scenes.begin(0., 0);
    menu.layout(&mut ui, viewport());
    assert!(menu.navigate(Movement::List(Navigation::Down), true));
    assert_eq!(menu.games[1].selected(), Some(4));
}
