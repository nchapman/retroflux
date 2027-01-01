use super::*;
use std::thread;

#[test]
fn identical_committed_cursor_does_not_extend_the_idle_deadline() {
    let writes = Arc::new(Mutex::new(Writes::default()));
    let (wake, _rx) = tokio::sync::mpsc::channel(1);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let clock = Arc::new(Mutex::new(start));
    let now = clock.clone();
    let mut prefs = Preferences::new(&writes, wake, move || *now.lock().unwrap());
    let cursor = Some(Checkpoint {
        folders: vec![],
        cursor: None,
    });
    prefs.navigation.next(cursor.clone());
    prefs.zoom.next(Some(100));
    *clock.lock().unwrap() = at(200);
    prefs.zoom.next(Some(115));
    *clock.lock().unwrap() = at(400);
    prefs.navigation.next(cursor);
    prefs.zoom.next(Some(115));
    let mut writes = writes.lock().unwrap();
    assert!(writes.take_ready(at(499)).is_none());
    assert_eq!(
        writes.take_ready(at(500)),
        Some((File::Navigation, "-".into()))
    );
    assert!(writes.take_ready(at(699)).is_none());
    assert_eq!(writes.take_ready(at(700)), Some((File::Zoom, "115".into())));
    assert_eq!(writes.deadline(), None);
}

#[test]
fn flush_releases_only_the_latest_checkpoint_and_zoom_once() {
    let writes = Arc::default();
    let (wake, _rx) = tokio::sync::mpsc::channel(1);
    let now = Instant::now();
    let mut prefs = Preferences::new(&writes, wake, move || now);
    let key = blake3::hash(b"game");
    for cursor in [None, Some(key)] {
        prefs.navigation.next(Some(Checkpoint {
            folders: vec![],
            cursor,
        }));
    }
    prefs.zoom.next(Some(110));
    prefs.zoom.next(Some(120));
    {
        let mut writes = writes.lock().unwrap();
        assert!(writes.take_ready(now).is_none());
        writes.flush(now);
        assert_eq!(writes.take_ready(now), Some((File::Zoom, "120".into())));
        assert_eq!(
            writes.take_ready(now),
            Some((File::Navigation, key.to_string()))
        );
    }
    prefs.zoom.next(Some(120));
    assert!(writes.lock().unwrap().take_ready(now + IDLE).is_none());
}

#[test]
fn idle_worker_persists_without_host_updates_or_an_ambient_runtime() {
    let home = tempfile::tempdir().unwrap();
    let local = LocalDir {
        dir: home.path().join(".retroflux"),
        id: blake3::hash(b"test"),
    };
    let tasks = super::super::Wake::default();
    let (tx, rx) = mpsc::channel();
    tasks.connect(Arc::new(move || tx.send(()).unwrap()));
    let history = History::load(home.path(), &local, tasks).unwrap();
    history.save(&[], &Page::new(Location::Root));
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(fs::read_to_string(local.path("library")).unwrap(), "-");
}

#[test]
fn shutdown_flushes_both_preferences_before_the_idle_timer() {
    let home = tempfile::tempdir().unwrap();
    let local = LocalDir {
        dir: home.path().join(".retroflux"),
        id: blake3::hash(b"test"),
    };
    let mut history = History::load(home.path(), &local, Default::default()).unwrap();
    history.save(&[], &Page::new(Location::Root));
    history.set_zoom(115);
    history
        .shutdown_until(Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(fs::read_to_string(local.path("library")).unwrap(), "-");
    assert_eq!(fs::read_to_string(local.path("zoom")).unwrap(), "115");
}

fn stalled_history(finished: mpsc::Receiver<()>) -> History {
    let (wake, _rx) = tokio::sync::mpsc::channel(1);
    let writes = Arc::default();
    let mut history = History {
        root: PathBuf::new(),
        restore: VecDeque::new(),
        cursor: None,
        zoom: None,
        preferences: Some(Preferences::new(&writes, wake, Instant::now)),
        writes,
        finished,
    };
    history.set_zoom(115);
    history
}

#[test]
fn explicit_shutdown_bounds_the_wait_for_history_storage() {
    let (block, wait) = mpsc::channel::<()>();
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        let history = stalled_history(wait);
        let _ = done.send(
            history
                .shutdown_until(Instant::now() + Duration::from_secs(2))
                .unwrap_err()
                .kind(),
        );
    });
    let result = completed.recv_timeout(Duration::from_secs(1));
    drop(block);
    assert_eq!(result.unwrap(), io::ErrorKind::TimedOut);
}

#[test]
fn shutdown_does_not_wait_forever_for_history_storage() {
    let (block, wait) = mpsc::channel::<()>();
    let (done, completed) = mpsc::channel();
    thread::spawn(move || {
        drop(stalled_history(wait));
        let _ = done.send(());
    });
    let result = completed.recv_timeout(std::time::Duration::from_secs(1));
    drop(block);
    assert!(result.is_ok());
}

#[test]
fn failed_preferences_are_reported_separately_and_identical_values_can_retry() {
    let home = tempfile::tempdir().unwrap();
    let local = LocalDir {
        dir: home.path().join(".retroflux"),
        id: blake3::hash(b"test"),
    };
    fs::write(&local.dir, []).unwrap();
    let mut history = History::load(home.path(), &local, Default::default()).unwrap();
    let page = Page::new(Location::Root);
    history.save(&[], &page);
    history.set_zoom(110);
    history.flush_navigation();
    let until = Instant::now() + Duration::from_secs(5);
    while history.writes.lock().unwrap().failures.len() != 2 {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let failures = [history.take_failure(), history.take_failure()];
    assert!(failures.contains(&Some(File::Zoom)));
    assert!(failures.contains(&Some(File::Navigation)));
    assert!(!history.needs_poll());
    fs::remove_file(&local.dir).unwrap();
    history.save(&[], &page);
    history.set_zoom(110);
    history
        .shutdown_until(Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(fs::read_to_string(local.path("library")).unwrap(), "-");
    assert_eq!(fs::read_to_string(local.path("zoom")).unwrap(), "110");
}
