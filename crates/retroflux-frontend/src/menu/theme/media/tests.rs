use super::*;
use retroflux_theme::Theme;
use std::fs;

fn layer(dir: &std::path::Path, body: &str) -> Element {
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
    player.begin();
    player.animated = true;
    player.videos = true;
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
    let mut player = Playback::default();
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
    assert!(player.fade.is_some());
    let Display::Moving(b, 1.) = display(&mut player, &e, start + Duration::from_millis(150))
    else {
        panic!()
    };
    assert!(b.pixels[0] >= 250);
    assert_eq!(player.fade, None);
    assert_eq!(player.deadline(), Some(start + Duration::from_millis(200)));
    let end = advance(&mut player);
    assert!(matches!(display(&mut player, &e, end), Display::Still));
    assert_eq!(player.deadline(), None);
    assert!(!player.pending());
}

#[test]
fn stale_work_cannot_replace_a_new_animation_and_finite_playback_goes_idle() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("bad.gif"), b"GIF").unwrap();
    let bad = layer(
        dir.path(),
        r#"<animation name="bad"><path>./bad.gif</path></animation>"#,
    );
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
        for i in 0..=1 {
            let mut frame = gif::Frame::from_indexed_pixels(1, 1, vec![i], None);
            frame.delay = 20;
            encoder.write_frame(&frame).unwrap();
        }
    }
    fs::write(dir.path().join("good.gif"), bytes).unwrap();
    let good = layer(
        dir.path(),
        r#"<animation name="good"><path>./good.gif</path>
        <speed>2</speed><direction>reverse</direction><iterationCount>1</iterationCount></animation>"#,
    );
    let mut player = Playback::default();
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
    player.presented(drawn);
    assert_eq!(player.deadline(), Some(drawn + super::super::motion::FRAME));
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
