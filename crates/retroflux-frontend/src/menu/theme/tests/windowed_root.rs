use super::*;
use std::sync::mpsc::{self, Receiver};

fn library(primary: &str) -> (tempfile::TempDir, Menu, Receiver<()>) {
    let dir = fixture(&format!(r#"<view name="system">{primary}</view>"#));
    let root = dir.path().join("roms");
    for n in 0..65 {
        fs::create_dir_all(root.join(format!("system{n:02}/Games"))).unwrap();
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
    let (tx, rx) = mpsc::channel();
    menu.set_waker(Arc::new(move || {
        let _ = tx.send(());
    }));
    (dir, menu, rx)
}

fn layout_until(
    menu: &mut Menu,
    ui: &mut Ui,
    wakes: &Receiver<()>,
    ready: impl Fn(&Menu) -> bool,
) -> Frame<Message> {
    let mut frame = menu.layout(ui, viewport());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready(menu) {
        wakes
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if menu.update() {
            frame = menu.layout(ui, viewport());
        }
    }
    frame
}

#[test]
fn wrapped_neighbor_is_inert_until_the_visible_row_arrives() {
    let (_dir, mut menu, wakes) = library(
        r#"<carousel name="systems"><pos>0 0</pos><size>1 1</size>
        <maxItemCount>3</maxItemCount><itemSize>0.2 0.2</itemSize></carousel>"#,
    );
    let mut ui = crate::ui::new();
    let frame = layout_until(&mut menu, &mut ui, &wakes, |menu| {
        matches!(
            menu.theme.as_ref().unwrap().navigation,
            NavigationMode::Carousel
        )
    });
    let listing = menu.browser.as_ref().unwrap().listing();
    let last = listing.count().unwrap() - 1;
    assert!(listing.get(last).is_none());
    assert_eq!(menu.visible_rows, [0, 1, last]);
    assert!(!menu.needs_tick());
    assert_eq!(frame.confirm(), Some(&Message::Browse(0)));
    let press = *frame.hit_test(100., 240.).unwrap();
    assert_eq!(press, Message::PendingRow);

    let loaded = layout_until(&mut menu, &mut ui, &wakes, |menu| !menu.loading());
    assert_eq!(loaded.hit_test(100., 240.), Some(&Message::Browse(last)));
    menu.apply(press);
    assert_eq!(menu.browser.as_ref().unwrap().depth(), 0);
    assert_eq!(menu.browser.as_ref().unwrap().index(), 0);
}

#[test]
fn direct_jump_to_unloaded_system_keeps_grid_navigation_without_stale_targets() {
    let (_dir, mut menu, wakes) = library(
        r#"<grid name="systems"><pos>0 0</pos><size>1 1</size>
        <itemSize>0.25 0.25</itemSize><itemScale>1</itemScale></grid>"#,
    );
    let mut ui = crate::ui::new();
    let frame = layout_until(&mut menu, &mut ui, &wakes, |menu| !menu.loading());
    assert_eq!(frame.hit_test(80., 60.), Some(&Message::Browse(0)));
    let browser = menu.browser.as_mut().unwrap();
    assert!(browser.listing().get(40).is_none());
    assert!(browser.select(40));
    let waiting = menu.layout(&mut ui, viewport());
    assert_eq!(waiting.confirm(), None);
    assert_eq!(waiting.hit_test(80., 60.), None);
    assert!(!menu.theme.as_ref().unwrap().pending());
    assert!(!menu.needs_tick());
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    assert_eq!(menu.browser.as_ref().unwrap().index(), 44);

    let loaded = layout_until(&mut menu, &mut ui, &wakes, |menu| !menu.loading());
    assert_eq!(loaded.confirm(), Some(&Message::Browse(44)));
    assert_eq!(loaded.hit_test(80., 300.), Some(&Message::Browse(44)));
}
