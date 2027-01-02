use super::*;
use std::fs;
use std::time::{Duration, Instant};

fn fixture() -> io::Result<(tempfile::TempDir, Catalog)> {
    let home = tempfile::tempdir()?;
    let root = home.path().join("ROMs");
    let state = home.path().join("private");
    fs::create_dir(&state)?;
    fs::create_dir(home.path().join("ES-DE"))?;
    fs::create_dir_all(root.join("gb/Shelf"))?;
    for i in 0..20 {
        fs::write(root.join(format!("gb/Shelf/Game {i:02}.gb")), [])?;
    }
    let catalog = Catalog::open_working(root, Default::default(), &state)?;
    Ok((home, catalog))
}

fn receive(list: &mut VirtualList) -> io::Result<Reply> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while list.loading() {
        if let Some(result) = list.poll() {
            assert!(!list.loading());
            assert!(list.poll().is_none());
            return result;
        }
        assert!(Instant::now() < deadline, "no worker reply");
        thread::yield_now();
    }
    panic!("no request outstanding")
}

#[test]
fn browsing_never_builds_an_index() -> io::Result<()> {
    let (_home, catalog) = fixture()?;
    let mut list = VirtualList::new(catalog.clone(), &["gb"], 3)?;
    assert!(list.poll().is_none());
    list.request(Request::Show(0));
    assert_eq!(
        receive(&mut list).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    catalog.index_all_games(&["gb"])?;
    list.reopen(Request::Show(0));
    assert!(matches!(
        receive(&mut list)?,
        Reply::Screen { total: 20, .. }
    ));
    list.shutdown().unwrap();
    Ok(())
}

#[test]
fn jumps_replace_unpolled_work_and_only_return_the_visible_screen() -> io::Result<()> {
    let (_home, catalog) = fixture()?;
    catalog.index_all_games(&["gb"])?;
    let mut list = VirtualList::new(catalog, &["gb"], 3)?;
    for first in 0..=15 {
        list.request(Request::Show(first));
    }
    let Reply::Screen {
        first,
        total,
        cards,
        ..
    } = receive(&mut list)?
    else {
        panic!()
    };
    assert_eq!((first, total, cards.len()), (15, 20, 3));
    list.request(Request::Show(16));
    let Reply::Screen { cards: next, .. } = receive(&mut list)? else {
        panic!()
    };
    assert_eq!(next[..2], cards[1..]);
    list.request(Request::Show(19));
    let Reply::Screen { cards, .. } = receive(&mut list)? else {
        panic!()
    };
    assert_eq!(cards.len(), 1);
    list.request(Request::Show(21));
    assert!(matches!(receive(&mut list)?, Reply::Screen { cards, .. } if cards.is_empty()));
    list.shutdown().unwrap();
    Ok(())
}

#[test]
fn reopen_survives_coalescing_and_restores_by_identity_after_a_rank_change() -> io::Result<()> {
    let (home, catalog) = fixture()?;
    catalog.index_all_games(&["gb"])?;
    let mut list = VirtualList::new(catalog.clone(), &["gb"], 3)?;
    list.request(Request::Show(5));
    let Reply::Screen {
        revision, cards, ..
    } = receive(&mut list)?
    else {
        panic!()
    };
    let selected = &cards[0];
    fs::write(home.path().join("ROMs/gb/Shelf/Alpha.gb"), [])?;
    catalog.index_all_games(&["gb"])?;
    list.request(Request::Detail(selected.clone()));
    assert_eq!(
        receive(&mut list).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    list.request(Request::Show(0));
    list.reopen(Request::Show(10));
    list.request(Request::Restore {
        system: selected.system.clone(),
        path: selected.path.clone(),
    });
    let Reply::Screen {
        revision: new,
        first,
        cards: restored,
        ..
    } = receive(&mut list)?
    else {
        panic!()
    };
    assert_ne!(new, revision);
    assert_eq!(first, 6);
    assert_eq!(&restored[0], selected);
    list.request(Request::Detail(selected.clone()));
    let Reply::Detail(game) = receive(&mut list)? else {
        panic!()
    };
    assert_eq!(game.system.id, selected.system);
    assert_eq!(game.path, game.system.root.join(&selected.path));
    list.request(Request::Restore {
        system: "gb".into(),
        path: "missing.gb".into(),
    });
    assert!(matches!(receive(&mut list)?, Reply::Missing));
    list.shutdown().unwrap();
    Ok(())
}
