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
    let cursor = Checkpoint {
        folders: vec![],
        cursor: None,
    };
    prefs.navigation.next(cursor.clone());
    prefs.zoom.next(100);
    *clock.lock().unwrap() = at(200);
    prefs.zoom.next(115);
    *clock.lock().unwrap() = at(400);
    prefs.navigation.next(cursor);
    prefs.zoom.next(115);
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
        prefs.navigation.next(Checkpoint {
            folders: vec![],
            cursor,
        });
    }
    prefs.zoom.next(110);
    prefs.zoom.next(120);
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
    prefs.zoom.next(120);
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

fn history_without_worker(
    finished: mpsc::Receiver<()>,
    now: impl Fn() -> Instant + Clone + Send + 'static,
) -> History {
    let (wake, _rx) = tokio::sync::mpsc::channel(1);
    let writes = Arc::default();
    History {
        root: PathBuf::new(),
        restore: VecDeque::new(),
        cursor: None,
        zoom: None,
        preferences: Some(Preferences::new(&writes, wake, now)),
        writes,
        finished,
    }
}

fn stalled_history(finished: mpsc::Receiver<()>) -> History {
    let mut history = history_without_worker(finished, Instant::now);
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
fn identical_value_retries_without_consuming_the_failure_warning() {
    let home = tempfile::tempdir().unwrap();
    let local = LocalDir {
        dir: home.path().join(".retroflux"),
        id: blake3::hash(b"test"),
    };
    fs::write(&local.dir, []).unwrap();
    let tasks = super::super::Wake::default();
    let (tx, rx) = mpsc::channel();
    tasks.connect(Arc::new(move || tx.send(()).unwrap()));
    let mut history = History::load(home.path(), &local, tasks.clone()).unwrap();
    history.set_zoom(110);
    history.flush_navigation();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();

    tasks.rearm();
    fs::remove_file(&local.dir).unwrap();
    history.set_zoom(110);
    history.flush_navigation();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(fs::read_to_string(local.path("zoom")).unwrap(), "110");
    assert_eq!(history.take_failure(), Some(File::Zoom));
    assert_eq!(history.take_failure(), None);
    history.set_zoom(110);
    assert!(!history.needs_poll());
}

#[test]
fn obsolete_failure_does_not_postpone_a_newer_value() {
    let (_, finished) = mpsc::channel();
    let start = Instant::now();
    let clock = Arc::new(Mutex::new(start));
    let now = clock.clone();
    let mut history = history_without_worker(finished, move || *now.lock().unwrap());

    history.set_zoom(110);
    let due = start + IDLE;
    assert_eq!(
        history.writes.lock().unwrap().take_ready(due),
        Some((File::Zoom, "110".into()))
    );

    // The writer is still saving 110 when the owner queues 120.
    *clock.lock().unwrap() = due;
    history.set_zoom(120);
    history.writes.lock().unwrap().failed(File::Zoom);
    assert_eq!(history.take_failure(), Some(File::Zoom));

    *clock.lock().unwrap() = due + Duration::from_millis(200);
    history.set_zoom(120);
    assert_eq!(
        history.writes.lock().unwrap().take_ready(due + IDLE),
        Some((File::Zoom, "120".into()))
    );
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
