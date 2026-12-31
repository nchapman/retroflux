use super::*;
use crate::cadence::Cadence;
use retroflux_theme::Theme;
use retroflux_ui::SoftwareRenderer;

fn label(properties: &str) -> Element {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("capabilities.xml"), "<themeCapabilities/>").unwrap();
    std::fs::write(dir.path().join("theme.xml"), format!(r#"<theme><view name="gamelist"><text name="field">
        <pos>0.25 0.25</pos><size>0.5 0.25</size><fontSize>0.1</fontSize><lineSpacing>1</lineSpacing>
        {properties}</text></view></theme>"#)).unwrap();
    Theme::open(dir.path())
        .unwrap()
        .compile("gb", "Game Boy", &Default::default(), 2.)
        .unwrap()
        .view("gamelist")[0]
        .clone()
}

fn draw(e: &Element, previous: Option<Scroll>, now: Instant, index: usize) -> (Scroll, Vec<u16>) {
    let viewport = Viewport::new(320, 160, 160., 1.).unwrap();
    let favorites = Default::default();
    let page = Page::Demo(Some(0), &favorites);
    let key = page.key(index);
    let origin = previous.as_ref().map_or(now, |scroll| scroll.start);
    let mut scroll = Scroll::begin(
        previous,
        &page,
        index,
        &key,
        viewport,
        now,
        Cadence::from_millihertz(Some(120_000)).next(origin, now),
    );
    let mut ui = crate::ui::new();
    let mut p = Painter {
        canvas: ui.canvas(viewport),
        visible_rows: &mut Vec::new(),
        assets: &mut Default::default(),
        playback: &mut Default::default(),
        now,
        width: 320.,
        height: 160.,
        scale: 1.,
    };
    p.layer(e, &page, index, &key, None, &mut scroll);
    let frame = p.canvas.finish();
    let mut pixels = vec![0; 320 * 160];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut pixels, 320)
        .unwrap();
    assert!(pixels.iter().any(|&v| v != 0));
    for (i, &pixel) in pixels.iter().enumerate() {
        if pixel != 0 {
            assert!((80..240).contains(&(i % 320)) && (40..80).contains(&(i / 320)));
        }
    }
    (scroll, pixels)
}

#[test]
fn marquee_sleeps_then_moves_and_restarts_on_selection() {
    let e = label(
        "<metadata>developer</metadata><defaultValue>A particularly long developer name</defaultValue><container>true</container><containerType>horizontal</containerType>",
    );
    let start = Instant::now();
    let (scroll, first) = draw(&e, None, start, 0);
    assert_eq!(scroll.deadline, Some(start + Duration::from_millis(1500)));
    let now = start + Duration::from_millis(2005);
    let (scroll, moved) = draw(&e, Some(scroll), now, 0);
    assert_ne!(first, moved);
    assert_eq!(
        scroll.deadline,
        Some(start + Duration::from_nanos(8_333_334) * 241)
    );
    let (scroll, reset) = draw(&e, Some(scroll), now, 1);
    assert_eq!(reset, first);
    assert_eq!(scroll.deadline, Some(now + Duration::from_millis(1500)));
}

#[test]
fn descriptions_default_to_vertical_and_respect_custom_pauses() {
    let e = label(
        "<metadata>description</metadata><defaultValue>First row\nNext row\nLast row</defaultValue><containerStartDelay>6</containerStartDelay><containerResetDelay>3</containerResetDelay><containerVerticalSnap>false</containerVerticalSnap>",
    );
    let start = Instant::now();
    let (scroll, first) = draw(&e, None, start, 0);
    assert_eq!(scroll.deadline, Some(start + Duration::from_secs(6)));
    let now = start + Duration::from_secs(7);
    let (scroll, last) = draw(&e, Some(scroll), now, 0);
    assert_ne!(first, last);
    let reset = scroll.deadline.unwrap();
    assert!(reset > now + Duration::from_secs(2));
    let (_, top) = draw(&e, Some(scroll), reset + Duration::from_millis(1), 0);
    assert_eq!(first, top);
}

#[test]
fn fitting_and_disabled_labels_stay_idle() {
    for properties in [
        "<text>Short</text><container>true</container><containerType>horizontal</containerType>",
        "<metadata>description</metadata><defaultValue>Two short\nlines</defaultValue>",
        "<metadata>description</metadata><defaultValue>One\nTwo\nThree</defaultValue><container>false</container>",
        "<text>A long text without container enabled</text><containerType>horizontal</containerType>",
    ] {
        assert!(
            draw(&label(properties), None, Instant::now(), 0)
                .0
                .deadline
                .is_none()
        );
    }
}

#[test]
fn wrapping_prefers_words_and_bounds_work_for_unbreakable_text() {
    assert_eq!(
        wrap("ab cde\n\nfg", |s| s.len() <= 4),
        ["ab", "cde", "", "fg"]
    );
    let mut measured = 0;
    let lines = wrap(&"猫".repeat(100_000), |s| {
        measured += s.len();
        false
    });
    assert_eq!(lines, vec!["猫"; 64]);
    assert!(measured < 8192);
}

#[test]
fn text_budget_applies_per_label_and_frame_without_splitting_utf8() {
    let viewport = Viewport::new(320, 160, 160., 1.).unwrap();
    let favorites = Default::default();
    let page = Page::Demo(Some(0), &favorites);
    let now = Instant::now();
    let cadence = Cadence::default();
    let begin = |previous| {
        Scroll::begin(
            previous,
            &page,
            0,
            &page.key(0),
            viewport,
            now,
            cadence.next(now, now),
        )
    };
    let mut scroll = begin(None);
    let long = "猫".repeat(4096);
    assert_eq!(scroll.bounded(&long).len(), 4095);
    for _ in 0..10 {
        scroll.bounded(&long);
    }
    assert!(scroll.bounded("猫").is_empty());
    assert_eq!(begin(Some(scroll)).bounded("猫"), "猫");
}
