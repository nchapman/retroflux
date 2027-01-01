use super::*;
use retroflux_theme::Theme;
use std::fs;

pub(super) fn layer(dir: &std::path::Path, body: &str) -> Element {
    fs::write(dir.join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    fs::write(
        dir.join("theme.xml"),
        format!(r#"<theme><view name="system">{body}</view></theme>"#),
    )
    .unwrap();
    Theme::open(dir)
        .unwrap()
        .compile("gb", "Game Boy", &Default::default(), 1.)
        .unwrap()
        .view("system")[0]
        .clone()
}

fn display(player: &mut Playback, e: &Element, now: Instant) -> Display {
    player.begin(player.cadence, true, true);
    let raster = Raster::new([32, 32], u32::MAX, false);
    let result = player.display(e, &Page::Demo(None, &Default::default()), 0, raster, now);
    player.finish();
    result
}

// Drive presentation time independently of file and decoder latency.
fn advance(player: &mut Playback) -> Instant {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        let due = player.deadline().expect("missing next deadline");
        if player.update(due) {
            return due;
        }
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
}

#[test]
fn delayed_preview_keeps_art_during_load_and_restores_it_after_last_frame() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("clip.mp4"), video::tests::red()).unwrap();
    let e = layer(
        dir.path(),
        r#"<video name="preview"><path>./clip.mp4</path>
        <imageType>cover</imageType><delay>3</delay><fadeInTime>0.1</fadeInTime>
        <iterationCount>1</iterationCount><onIterationsDone>image</onIterationsDone></video>"#,
    );
    let mut player = Playback {
        cadence: Cadence::from_millihertz(Some(120_000)),
        ..Default::default()
    };
    let now = Instant::now();
    assert!(matches!(display(&mut player, &e, now), Display::Still));
    assert!(!player.pending());
    assert_eq!(player.deadline(), Some(now + Duration::from_secs(3)));
    assert!(!player.update(now + Duration::from_secs(2)));
    let start = advance(&mut player);
    assert!(matches!(
        display(&mut player, &e, start),
        Display::Moving(_, 0.)
    ));
    assert_eq!(player.fade_end, Some(start + Duration::from_secs_f32(0.1)));
    let Display::Moving(b, 1.) = display(&mut player, &e, start + Duration::from_millis(150))
    else {
        panic!()
    };
    assert!(b.pixels[0] >= 250);
    assert_eq!(player.fade_end, None);
    assert_eq!(player.deadline(), Some(start + Duration::from_millis(200)));
    let end = advance(&mut player);
    assert!(matches!(display(&mut player, &e, end), Display::Still));
    assert_eq!(player.deadline(), None);
    assert!(!player.pending());
}

fn two_frame_gif(delay: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
        for i in 0..=1 {
            let mut frame = gif::Frame::from_indexed_pixels(1, 1, vec![i], None);
            frame.delay = delay;
            encoder.write_frame(&frame).unwrap();
        }
    }
    bytes
}

#[test]
fn fast_animation_skips_sub_frame_samples_at_the_display_rate() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("fast.gif"), two_frame_gif(2)).unwrap();
    let fast = layer(
        dir.path(),
        r#"<animation name="fast"><path>./fast.gif</path><speed>10</speed></animation>"#,
    );
    let mut player = Playback {
        cadence: Cadence::from_millihertz(Some(120_000)),
        ..Default::default()
    };
    let now = Instant::now();
    display(&mut player, &fast, now);
    assert_eq!(player.deadline(), Some(now));
    let start = advance(&mut player);
    assert_eq!(
        player.deadline(),
        Some(start + Duration::from_nanos(8_333_334))
    );
}

#[test]
fn stale_work_cannot_replace_a_new_animation_and_finite_playback_goes_idle() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("bad.gif"), b"GIF").unwrap();
    let bad = layer(
        dir.path(),
        r#"<animation name="bad"><path>./bad.gif</path></animation>"#,
    );
    fs::write(dir.path().join("good.gif"), two_frame_gif(20)).unwrap();
    let good = layer(
        dir.path(),
        r#"<animation name="good"><path>./good.gif</path>
        <speed>2</speed><direction>reverse</direction><iterationCount>1</iterationCount></animation>"#,
    );
    let mut player = Playback {
        cadence: Cadence::from_millihertz(Some(120_000)),
        ..Default::default()
    };
    let now = Instant::now();
    display(&mut player, &bad, now);
    display(&mut player, &good, now);
    let first = advance(&mut player);
    let Display::Moving(b, _) = display(&mut player, &good, first) else {
        panic!()
    };
    assert_eq!(&*b.pixels, &[0, 255, 0, 255]);
    assert_eq!(player.deadline(), Some(first + Duration::from_millis(100)));
    // If another layer caused a draw just before this frame was ready,
    // don't repaint the whole view twice in a few milliseconds.
    let drawn = first + Duration::from_millis(99);
    player.presented(player.cadence.next(drawn, drawn));
    player.presented(player.cadence.next(drawn, drawn + Duration::from_millis(1)));
    assert_eq!(
        player.deadline(),
        Some(drawn + Duration::from_nanos(8_333_334))
    );
    assert!(!player.update(first + Duration::from_millis(100)));
    let last = advance(&mut player);
    let Display::Moving(b, _) = display(&mut player, &good, last) else {
        panic!()
    };
    assert_eq!(&*b.pixels, &[255, 0, 0, 255]);
    assert!(player.deadline().is_none());
    display(&mut player, &bad, last);
    let failed = advance(&mut player);
    assert!(matches!(display(&mut player, &bad, failed), Display::Still));
    assert!(!player.pending() && player.deadline().is_none());
    display(&mut player, &good, failed);
    player.stop();
    assert!(!player.pending() && player.deadline().is_none());
}

#[test]
fn stalled_decoder_backs_off_and_resets_after_a_picture() {
    let now = Instant::now();
    let mut player = Playback::default();
    let spec = Spec {
        source: Source::Animation {
            path: "unused".into(),
            speed: 1.,
            direction: "normal".into(),
        },
        raster: Raster::new([1, 1], u32::MAX, false),
        iterations: 1,
    };
    let mut track = Track::new(Arc::new(spec), now, Duration::ZERO);
    let (tx, frames) = mpsc::sync_channel(1);
    let (request, _rx) = mpsc::sync_channel(1);
    track.session = Some(Session { request, frames });
    player.video.track = Some(track);
    let mut wakes = 0;
    while let Some(at) = player
        .deadline()
        .filter(|at| *at < now + Duration::from_secs(1))
    {
        assert!(!player.update(at));
        let delay = player.deadline().unwrap() - at;
        assert!((4..=32).contains(&delay.as_millis()));
        wakes += 1;
    }
    assert_eq!(wakes, 34, "wakes in one stalled second");
    let at = player.deadline().unwrap();
    let picture = Picture {
        width: 1,
        height: 1,
        pixels: [0; 4].into(),
    };
    tx.send(Frame::Picture(picture, Some(Duration::from_millis(50))))
        .unwrap();
    assert!(player.update(at));
    let next = at + Duration::from_millis(50);
    assert_eq!(player.deadline(), Some(next));
    assert!(!player.update(next));
    assert_eq!(player.deadline(), Some(next + Duration::from_millis(4)));
}

#[test]
fn first_picture_or_failure_wakes_without_polling_then_uses_source_timing() {
    let dir = tempfile::tempdir().unwrap();
    for valid in [false, true] {
        let bytes = if valid {
            two_frame_gif(20)
        } else {
            b"GIF".to_vec()
        };
        fs::write(dir.path().join("clip.gif"), bytes).unwrap();
        let clip = layer(
            dir.path(),
            r#"<animation name="clip"><path>./clip.gif</path></animation>"#,
        );
        let mut player = Playback::default();
        let (tx, rx) = mpsc::channel();
        player.wake.connect(Arc::new(move || {
            let _ = tx.send(());
        }));
        let now = Instant::now();
        display(&mut player, &clip, now);
        assert!(player.pending());
        assert_eq!(player.deadline(), None);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        player.wake.rearm();
        assert!(player.update(now));
        assert!(!player.pending());
        assert_eq!(
            player.deadline(),
            valid.then_some(now + Duration::from_millis(200))
        );
    }
}

#[test]
fn rapid_scene_changes_keep_only_the_current_preview_delay() {
    let dir = tempfile::tempdir().unwrap();
    let preview = |delay| {
        layer(
            dir.path(),
            &format!(
                r#"<video name="preview"><path>./clip.mp4</path><imageType>cover</imageType><delay>{delay}</delay></video>"#
            ),
        )
    };
    let first = preview(3);
    let next = preview(1);
    let mut player = Playback::default();
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    for (ms, e, due) in [
        (0, &first, 3000),
        (40, &next, 1040),
        (80, &first, 3080),
        (120, &first, 3080),
    ] {
        assert!(matches!(display(&mut player, e, at(ms)), Display::Still));
        assert_eq!(player.deadline(), Some(at(due)));
    }
    player.stop();
    assert_eq!(player.deadline(), None);
    display(&mut player, &first, at(300));
    assert_eq!(player.deadline(), Some(at(3300)));
}
