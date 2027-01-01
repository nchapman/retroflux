use super::*;
use rxrust::Context;
use std::sync::Arc;

fn start(home: &Path) -> Setup {
    Setup::new(Installation {
        data: home.join("data"),
        cores: InstalledCores::Bundled(home.join("cores")),
        home: home.join("Retroflux"),
        storage_access: false,
        choosing: false,
        shows_folders: false,
        describe: |path| path.display().to_string(),
    })
    .0
}

#[test]
fn notices_follow_the_page_and_folder_attempt_not_access_retries() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("data")).unwrap();
    std::fs::write(temp.path().join("data/library.toml"), "invalid").unwrap();
    let mut setup = start(temp.path());
    assert!(setup.note.as_ref().unwrap().contains("settings"));
    let pick = Action::Choose { new: false };
    setup.apply(pick);
    assert!(setup.note.is_none());
    setup.apply(Action::Allow);
    setup.access(false);
    let denial = setup.note.clone().unwrap();
    setup.apply(Action::Allow);
    setup.back();
    assert_eq!(setup.note.as_ref(), Some(&denial));
    setup.apply(Action::Allow);
    assert!(matches!(
        setup.access(true),
        Outcome::Request(Request::ChooseFolder)
    ));
    assert!(setup.note.is_none());
    setup.folder(Err("Unavailable".into()));
    setup.folder(Err("Late".into()));
    assert_eq!(setup.note.as_deref(), Some("Unavailable"));
    setup.apply(pick);
    setup.folder(Ok(None));
    assert!(setup.note.is_none());
}

#[test]
fn visits_reuse_the_graph_and_dropping_setup_releases_subscribers() {
    let temp = tempfile::tempdir().unwrap();
    let mut setup = start(temp.path());
    let token = Arc::new(());
    let weak = Arc::downgrade(&token);
    setup.changes.clone().subscribe(move |_| {
        let _ = &token;
    });
    let count = setup.changes.inner().subscriber_count();
    setup.access(true);
    for _ in 0..16 {
        setup.apply(Action::Choose { new: false });
        setup.folder(Err("Unavailable".into()));
        setup.show();
        assert!(setup.note.is_none());
        assert_eq!(setup.changes.inner().subscriber_count(), count);
    }
    assert!(weak.upgrade().is_some());
    drop(setup);
    assert!(weak.upgrade().is_none());
}
