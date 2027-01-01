use super::*;
use crate::queue::{BACKGROUND, Queue, Stage};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

#[derive(Clone, Default)]
struct Database {
    requests: Arc<Mutex<Vec<Vec<String>>>>,
    fail_images: Arc<AtomicBool>,
    image_requests: Arc<Mutex<Vec<String>>>,
    on_first_image: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Provider for Database {
    fn identify(&mut self, system: &str, stems: &[&str]) -> io::Result<Vec<Option<Match>>> {
        self.requests.lock().unwrap().push(
            stems
                .iter()
                .map(|name| format!("{system}/{name}"))
                .collect(),
        );
        Ok(stems
            .iter()
            .map(|stem| {
                (*stem != "Unknown").then(|| {
                    (
                        Enrichment {
                            name: format!("Title {stem}"),
                            description: Some("Example description".into()),
                            ..Default::default()
                        },
                        Some(format!("/{stem}.webp")),
                    )
                })
            })
            .collect())
    }

    fn artwork(&self, remote: &str) -> io::Result<Vec<u8>> {
        let mut requests = self.image_requests.lock().unwrap();
        requests.push(remote.to_owned());
        if requests.len() == 1
            && let Some(change) = &self.on_first_image
        {
            change();
        }
        if self.fail_images.load(Ordering::Relaxed) {
            return Err(io::Error::other("offline"));
        }
        let mut bytes = vec![];
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&[1, 2, 3], 1, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        Ok(bytes)
    }
}

struct Fixture {
    home: tempfile::TempDir,
    catalog: Catalog,
    db: Database,
}

impl Fixture {
    fn new(names: &[&str]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("roms");
        for name in names {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, []).unwrap();
        }
        let catalog = Catalog::new(root, Default::default());
        Self {
            home,
            catalog,
            db: Database::default(),
        }
    }

    fn service(&self, mode: Mode) -> Service {
        Service::with_provider(
            self.catalog.clone(),
            self.home.path().join("roms"),
            self.home.path().into(),
            vec!["*".to_owned()].into(),
            mode,
            self.db.clone(),
            Duration::ZERO,
            Duration::from_millis(5),
        )
        .unwrap()
    }

    fn games(&self) -> Vec<Game> {
        self.catalog
            .games(&["*"])
            .collect::<io::Result<_>>()
            .unwrap()
    }
}

fn wait_for<T>(mut result: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = result() {
            return value;
        }
        assert!(Instant::now() < end, "timed out waiting for metadata");
        thread::yield_now();
    }
}

fn ack(reply: io::Result<Reply>) -> JobId {
    reply
        .unwrap()
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap()
}

fn finished(service: &Service, id: JobId) -> Progress {
    wait_for(|| {
        assert!(service.error().is_none());
        service
            .progress()
            .into_iter()
            .find(|p| p.id == id && p.status == Status::Finished)
    })
}

#[test]
fn stalled_coordinator_reports_timeout_without_claiming_handoff() {
    struct Blocked(mpsc::SyncSender<()>);
    impl Clone for Blocked {
        fn clone(&self) -> Self {
            let _ = self.0.send(());
            Self(self.0.clone())
        }
    }
    impl Provider for Blocked {
        fn identify(&mut self, _: &str, _: &[&str]) -> io::Result<Vec<Option<Match>>> {
            unreachable!()
        }
        fn artwork(&self, _: &str) -> io::Result<Vec<u8>> {
            unreachable!()
        }
    }
    let f = Fixture::new(&["gb/A.gb"]);
    let (block, wait) = mpsc::sync_channel(0);
    let service = Service::with_provider(
        f.catalog.clone(),
        f.catalog.root().into(),
        f.home.path().into(),
        Arc::default(),
        Mode::Scoped,
        Blocked(block),
        Duration::ZERO,
        Duration::ZERO,
    )
    .unwrap();
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    let (done, finished) = mpsc::channel();
    thread::spawn(move || done.send(service.shutdown()).ok());
    let result = finished.recv_timeout(Duration::from_secs(3));
    assert!(f.catalog.metadata_lease().is_err());
    drop(wait);
    assert_eq!(result.unwrap().unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[test]
fn shutdown_reports_coordinator_failure_and_releases_the_lease() {
    let f = Fixture::new(&["gb/A.gb"]);
    fs::write(f.home.path().join(".retroflux"), []).unwrap();
    let service = f.service(Mode::Scoped);
    let kind = wait_for(|| service.error());
    assert_eq!(service.shutdown().unwrap_err().kind(), kind);
    let _lease = f.catalog.metadata_lease().unwrap();
}

#[test]
fn foreground_commit_notifies_a_sleeping_owner_after_delivery() {
    let f = Fixture::new(&["gb/A.gb"]);
    let mut service = f.service(Mode::Scoped);
    let (send, receive) = mpsc::sync_channel(1);
    service.set_waker(move || {
        let _ = send.try_send(());
    });
    service.viewport(f.games());
    receive.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        service
            .changes()
            .iter()
            .any(|change| change.descriptions.is_some())
    );
    service.shutdown().unwrap();
}

#[test]
fn shutdown_publishes_pending_edits_and_allows_immediate_reopen() {
    let mut f = Fixture::new(&["gb/A.gb"]);
    let state = f.home.path().join("catalog");
    fs::create_dir(&state).unwrap();
    fs::create_dir(f.catalog.data_dir()).unwrap();
    let open = || Catalog::open_working(f.home.path().join("roms"), Default::default(), &state);
    f.catalog = open().unwrap();
    let service = f.service(Mode::Scoped);
    // Queue an edit only after the startup checkpoint, with no downloads to flush it.
    wait_for(|| service.shared.lock().unwrap().initialized.then_some(()));
    f.catalog.set_favorite(&f.games()[0], true).unwrap();
    assert!(f.catalog.publication_pending().unwrap());
    service.shutdown().unwrap();
    assert!(!f.catalog.publication_pending().unwrap());
    drop(f.catalog);
    f.catalog = open().unwrap();
    assert!(f.games()[0].is_favorite());
}

#[test]
fn image_retry_rechecks_local_art_and_matching_description_and_stops_after_one_retry() {
    for change in ["none", "description", "art"] {
        let mut f = Fixture::new(&["gb/A.gb"]);
        let data = f.catalog.data_dir().to_owned();
        f.db.fail_images.store(true, Ordering::Relaxed);
        f.db.on_first_image = Some(Arc::new(move || match change {
            "art" => {
                let dir = data.join("downloaded_media/gb/covers");
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join("A.png"), b"local").unwrap();
            }
            "description" => {
                let path = data.join("gamelists/gb/gamelist.xml");
                let xml = fs::read_to_string(&path).unwrap();
                fs::write(path, xml.replace("Example description", "Edited")).unwrap();
            }
            _ => (),
        }));
        let service = f.service(Mode::Jobs);
        let p = finished(&service, ack(service.download(Scope::Library)));
        let requests = f.db.image_requests.lock().unwrap();
        if change == "none" {
            assert_eq!(*requests, ["/A.webp", "/A.webp"]);
            assert_eq!(p.failed, 1);
        } else {
            assert_eq!(*requests, ["/A.webp"], "{change}");
            assert_eq!(p.present, 1);
        }
    }
}

#[test]
fn working_download_publishes_descriptions_before_installing_images() {
    let mut f = Fixture::new(&["gb/A.gb", "gb/sub/B.gb"]);
    let state = f.home.path().join("catalog");
    fs::create_dir(&state).unwrap();
    fs::create_dir(f.catalog.data_dir()).unwrap();
    f.catalog =
        Catalog::open_working(f.home.path().join("roms"), Default::default(), &state).unwrap();
    let service = f.service(Mode::Jobs);
    let progress = finished(&service, ack(service.download(Scope::System("gb".into()))));
    assert_eq!(progress.downloaded, 2);
    let data = f.catalog.data_dir();
    assert!(
        data.join("downloaded_media/gb/miximages/sub/B.webp")
            .is_file()
    );
    let xml = fs::read_to_string(data.join("gamelists/gb/gamelist.xml")).unwrap();
    assert!(xml.contains("<name>Title B</name>"));
    assert!(!f.catalog.publication_pending().unwrap());
}

#[test]
fn system_download_uses_the_same_pipeline_for_nested_games_and_skips_curated_and_other_systems() {
    let f = Fixture::new(&[
        "gb/A.gb",
        "gb/sub/B.gb",
        "gb/Local.gb",
        "gb/Unknown.gb",
        "nes/Other.nes",
    ]);
    let dir = f.catalog.data_dir().join("gamelists/gb");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("gamelist.xml"),
        "<gameList><game><path>./Local.gb</path><name>Curated</name></game></gameList>",
    )
    .unwrap();
    let service = f.service(Mode::Jobs);
    let id = ack(service.download(Scope::System("gb".into())));
    let p = finished(&service, id);
    assert_eq!(
        (
            p.discovered,
            p.downloaded,
            p.present,
            p.unmatched,
            p.failed,
            p.discovery_errors
        ),
        (4, 2, 1, 1, 0, 0)
    );
    let requests = f.db.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let mut names = requests[0].clone();
    names.sort();
    assert_eq!(names, ["gb/A", "gb/B", "gb/Unknown"]);
    assert!(
        f.catalog
            .data_dir()
            .join("downloaded_media/gb/miximages/sub/B.webp")
            .exists()
    );
    assert!(f.games().iter().any(|game| game.name == "Curated"));
    let id = ack(service.download(Scope::System("missing".into())));
    assert_eq!(finished(&service, id).discovery_errors, 1);
}

#[test]
fn restart_preserves_pause_and_scope_but_scoped_sessions_never_restore_or_start_jobs() {
    let f = Fixture::new(&["gb/A.gb", "nes/Other.nes"]);
    let mut first = f.service(Mode::Jobs);
    first.set_active(false);
    let id = ack(first.download(Scope::System("gb".into())));
    ack(first.pause(id));
    drop(first);
    let mut scoped = f.service(Mode::Scoped);
    assert_eq!(
        scoped.download(Scope::Library).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    scoped.viewport(
        f.games()
            .into_iter()
            .filter(|g| g.system.id == "nes")
            .collect(),
    );
    wait_for(|| (!scoped.shared.lock().unwrap().pending).then_some(()));
    assert!(scoped.progress().is_empty());
    assert_eq!(f.db.requests.lock().unwrap()[0], ["nes/Other"]);
    drop(scoped);
    let resumed = f.service(Mode::Jobs);
    wait_for(|| {
        resumed
            .progress()
            .into_iter()
            .find(|p| p.id == id && p.status == Status::Paused)
    });
    ack(resumed.resume(id));
    assert_eq!(finished(&resumed, id).downloaded, 1);
    assert_eq!(f.db.requests.lock().unwrap().len(), 2);
}

#[test]
fn reopening_recovers_intent_without_waiting_for_old_http() {
    #[derive(Clone)]
    struct Blocked {
        started: mpsc::Sender<()>,
        release: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl Provider for Blocked {
        fn identify(&mut self, _: &str, _: &[&str]) -> io::Result<Vec<Option<Match>>> {
            self.started.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            Ok(vec![None])
        }
        fn artwork(&self, _: &str) -> io::Result<Vec<u8>> {
            unreachable!()
        }
    }
    let f = Fixture::new(&["gb/A.gb"]);
    let root = f.home.path().join("roms");
    let (started, entered) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let first = Service::with_provider(
        Catalog::new(root.clone(), Default::default()),
        root,
        f.home.path().into(),
        vec!["gb".into()].into(),
        Mode::Jobs,
        Blocked {
            started,
            release: Arc::new(Mutex::new(wait)),
        },
        Duration::ZERO,
        Duration::ZERO,
    )
    .unwrap();
    let id = ack(first.download(Scope::Library));
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(first);
    let second = f.service(Mode::Jobs);
    assert_eq!(finished(&second, id).downloaded, 1);
    release.send(()).unwrap();
    assert_eq!(f.games()[0].name, "Title A");
}

#[test]
fn cancelling_a_queued_job_is_durable_and_does_not_start_io() {
    let f = Fixture::new(&["gb/A.gb"]);
    let mut first = f.service(Mode::Jobs);
    first.set_active(false);
    let id = ack(first.download(Scope::Library));
    ack(first.cancel(id));
    assert_eq!(first.progress()[0].status, Status::Cancelled);
    drop(first);
    let second = f.service(Mode::Jobs);
    let marker = ack(second.download(Scope::System("absent".into())));
    finished(&second, marker);
    assert_eq!(second.progress().len(), 1);
    assert!(f.db.requests.lock().unwrap().is_empty());
}

#[test]
fn artwork_coalesces_with_undrained_descriptions_but_never_replays_them() {
    let f = Fixture::new(&["gb/A.gb"]);
    let mut first = f.service(Mode::Library);
    assert_eq!(finished(&first, BACKGROUND).downloaded, 1);
    let changes = first.changes();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].artwork);
    assert_eq!(changes[0].descriptions.as_ref().unwrap().name, "Title A");
    assert!(first.changes().is_empty());
}

#[test]
fn interrupted_images_resume_from_verified_text_without_reidentifying() {
    let f = Fixture::new(&["gb/A.gb"]);
    f.db.fail_images.store(true, Ordering::Relaxed);
    let first = f.service(Mode::Library);
    assert_eq!(finished(&first, BACKGROUND).failed, 1);
    assert_eq!(f.games()[0].name, "Title A");
    drop(first);
    f.db.fail_images.store(false, Ordering::Relaxed);
    let mut second = f.service(Mode::Library);
    assert_eq!(finished(&second, BACKGROUND).downloaded, 1);
    let changes = second.changes();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].artwork && changes[0].descriptions.is_none());
    assert_eq!(f.db.requests.lock().unwrap().len(), 1);
    assert!(
        f.catalog
            .data_dir()
            .join("downloaded_media/gb/miximages/A.webp")
            .exists()
    );
}

#[test]
fn a_full_system_batch_does_not_block_another_job_or_the_background_cursor() {
    let f = Fixture::new(&["nes/Example.nes", "gb/Example.gb"]);
    for i in 0..queue::BATCH {
        fs::write(f.home.path().join(format!("roms/gb/{i}.gb")), []).unwrap();
    }
    let mut q = Queue::default();
    let dir = f.home.path().canonicalize().unwrap();
    let mut jobs = jobs::Jobs::new(&f.catalog, &["*"], &dir);
    jobs.enable(Mode::Library, &mut q).unwrap();
    let gb = jobs
        .apply(Command::Download(Scope::System("gb".into())), &mut q)
        .unwrap();
    let nes = jobs
        .apply(Command::Download(Scope::System("nes".into())), &mut q)
        .unwrap();
    assert!(jobs.feed(&mut q));
    assert_eq!(q.outstanding(gb), queue::BATCH);
    assert!(jobs.feed(&mut q), "the second explicit scope has capacity");
    assert_eq!(q.outstanding(nes), 1);
    assert!(jobs.feed(&mut q), "the background cursor also has capacity");
    assert_eq!(q.outstanding(BACKGROUND), queue::BATCH);
    assert_eq!(q.items.len(), queue::BATCH + 1, "overlap shares work");
}

#[test]
fn bulk_discovery_stops_at_capacity_and_restarts_after_completions() {
    let f = Fixture::new(&["gb/zero.gb"]);
    for i in 0..100 {
        fs::write(f.home.path().join(format!("roms/gb/{i}.gb")), []).unwrap();
    }
    let mut q = Queue::default();
    let dir = f.home.path().canonicalize().unwrap();
    let mut jobs = jobs::Jobs::new(&f.catalog, &["gb"], &dir);
    jobs.enable(Mode::Library, &mut q).unwrap();
    assert!(jobs.feed(&mut q));
    assert_eq!(q.items.len(), queue::BATCH);
    assert!(!jobs.feed(&mut q));
    let mut count = 0;
    loop {
        for path in q.ready(false, Instant::now()) {
            q.finish(&path, queue::Outcome::Present);
            count += 1;
        }
        jobs.collect(&mut q).unwrap();
        assert!(q.items.len() < 2 * queue::BATCH);
        if !jobs.feed(&mut q) {
            break;
        }
    }
    assert_eq!(count, 101);
    assert_eq!(jobs.snapshot()[0].status, Status::Finished);
}

#[test]
fn viewport_promotion_and_cancellation_share_one_inflight_task() {
    let f = Fixture::new(&["gb/A.gb", "gb/B.gb", "gb/C.gb"]);
    let games = f.games();
    let [a, b, c] = games.as_slice() else {
        panic!()
    };
    let mut q = Queue::default();
    q.discover(BACKGROUND, a.clone());
    q.discover(1, b.clone());
    q.discover(2, b.clone());
    q.discover(BACKGROUND, c.clone());
    let now = Instant::now();
    assert_eq!(q.ready(false, now)[0], b.path);
    q.viewport(vec![c.clone(), b.clone()], now);
    assert_eq!(q.ready(false, now), [c.path.clone(), b.path.clone()]);
    q.items.get_mut(&b.path).unwrap().stage = Stage::Identifying;
    q.cancel(1);
    q.viewport(vec![], now);
    assert!(q.items[&b.path].wanted());
    assert!(!q.ready(false, now).contains(&b.path));
    q.finish(&b.path, queue::Outcome::Downloaded);
    assert_eq!(q.outcomes, [(2, queue::Outcome::Downloaded)]);
}
