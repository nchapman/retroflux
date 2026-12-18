use retroflux_ui::{Ui, Viewport};

use super::*;

fn page(listing: Listing) -> Page {
    Page {
        location: Location::Root(PathBuf::new()),
        cursor: ListState::default(),
        listing,
    }
}

#[test]
fn back_restores_selection_and_scroll_from_the_cached_listing() {
    let games = (0..100)
        .map(|i| {
            Entry::Game(Game {
                name: format!("Example {i}"),
                path: format!("example{i}.gb").into(),
                emulator: None,
            })
        })
        .collect();
    let mut browser = Browser {
        parents: Vec::new(),
        page: page(Listing::Ready(games)),
        pending: None,
        details: None,
    };
    let mut ui = Ui::with_font("Inter Tight", crate::launcher::FONT.to_vec());
    let viewport = Viewport::new(640, 480, 480.0, 1.0).unwrap();
    ui.layout(viewport, browser.view().0);
    browser.navigate(Navigation::Last);
    browser.navigate(Navigation::Up);
    let visible = browser.page.cursor.visible();
    let frame = ui.layout(viewport, browser.view().0);
    let Some(&Message::Browse(index)) = frame.confirm() else {
        panic!()
    };
    assert_eq!(index, 98);
    let selected = browser.open(index, true).unwrap();
    assert_eq!(selected.name, "Example 98");
    assert_eq!(
        ui.layout(viewport, browser.view().0).confirm(),
        frame.confirm()
    );
    browser.open(index, false);
    assert!(browser.can_go_back());
    assert!(!browser.navigate(Navigation::First));
    browser.back();
    let restored = ui.layout(viewport, browser.view().0);
    assert!(restored.confirm() == frame.confirm());
    assert_eq!(browser.page.cursor.visible(), visible);
}

#[test]
fn backing_out_drops_the_pending_result_not_the_parent() {
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        details: None,
    };
    assert!(!browser.update());
    browser.back();
    tx.send(Err(io::ErrorKind::NotFound.into())).unwrap();
    assert!(!browser.update());
    assert!(!browser.loading());
    assert!(!browser.can_go_back());
    assert_eq!(browser.view().1, Some("Refresh"));
}

#[test]
fn a_new_folder_waits_for_an_abandoned_read_without_blocking_navigation() {
    let (tx, rx) = mpsc::channel();
    let folder = Folder {
        name: "Next".into(),
        sources: vec![],
    };
    let mut browser = Browser {
        parents: vec![page(Listing::Ready(vec![Entry::Folder(folder)]))],
        page: page(Listing::Reading),
        pending: Some(rx),
        details: None,
    };
    browser.back();
    browser.open(0, false);
    assert!(!browser.update());
    assert!(matches!(browser.page.listing, Listing::Queued));
    // Still tracking the original operation: no second worker may start yet.
    assert!(tx.send(Err(io::ErrorKind::NotFound.into())).is_ok());
    browser.update();
    assert!(matches!(browser.page.listing, Listing::Reading));
    browser.back();
    assert!(!browser.loading());
}

#[test]
fn failed_reads_offer_retry_instead_of_an_empty_listing() {
    let (tx, rx) = mpsc::channel();
    let mut browser = Browser {
        parents: vec![],
        page: page(Listing::Reading),
        pending: Some(rx),
        details: None,
    };
    tx.send(Err(io::ErrorKind::PermissionDenied.into()))
        .unwrap();
    assert!(browser.update());
    assert_eq!(browser.view().1, Some("Retry"));
}
