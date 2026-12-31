//! Offline benchmark: exercise the real scheduler, discovery, storage and activity
//! writer with synthetic games. One run per process so peak RSS is meaningful.
use retroflux_library::{Catalog, Enrichment, Game, System, acquisition_stats};
use retroflux_metadata::{Match, Mode, PEAK_QUEUED, Provider, Scope, Service, Status};
use std::fs;
use std::io::{self, Write};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone)]
struct Local(Vec<u8>);

impl Provider for Local {
    fn identify(&mut self, _: &str, stems: &[&str]) -> io::Result<Vec<Option<Match>>> {
        Ok(stems
            .iter()
            .map(|name| {
                Some((
                    Enrichment {
                        name: format!("Title {name}"),
                        description: Some("D".repeat(900)),
                        ..Default::default()
                    },
                    Some(format!("/{name}.webp")),
                ))
            })
            .collect())
    }
    fn artwork(&self, _: &str) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let full = args.first().is_some_and(|arg| arg == "--full");
    let (mode, size, backend) = match &args[usize::from(full)..] {
        [mode, size, backend]
            if full && backend == "working" && cfg!(feature = "sqlite-catalog") =>
        {
            (mode, size, "working")
        }
        [mode, size] => (mode, size, "xml"),
        [mode, size, backend]
            if backend == "xml" || (!full && matches!(backend.as_str(), "wal" | "delete")) =>
        {
            (mode, size, backend.as_str())
        }
        _ if full => {
            return Err(
                "expected (curated|empty) COUNT xml|working (working requires sqlite-catalog)"
                    .into(),
            );
        }
        _ => return Err("expected (curated|empty) COUNT [xml|wal|delete]".into()),
    };
    let flat = matches!(backend, "wal" | "delete");
    if flat && !cfg!(feature = "sqlite-bench") {
        return Err("SQLite requires --features sqlite-bench".into());
    }
    let count: usize = size.parse()?;
    if !(100..=10000).contains(&count) || !matches!(mode.as_str(), "curated" | "empty") {
        return Err("expected curated or empty and 100..10000 games".into());
    }
    let setup = Instant::now();
    let home = tempfile::tempdir()?;
    let root = home.path().join("roms");
    let gb = root.join("gb");
    fs::create_dir_all(&gb)?;
    let catalog = Catalog::new(root.clone(), Default::default());
    let lists = catalog.data_dir().join("gamelists/gb");
    fs::create_dir_all(&lists)?;
    let xml = lists.join("gamelist.xml");
    let mut fixture = io::BufWriter::new(fs::File::create(&xml)?);
    writeln!(fixture, "<gameList>")?;
    let description = "D".repeat(900);
    for i in 0..count {
        fs::write(gb.join(format!("{i:05}.gb")), [])?;
        if mode == "curated" {
            writeln!(
                fixture,
                "<game><path>./{i:05}.gb</path><name>Title {i:05}</name><desc>{description}</desc></game>"
            )?;
        }
    }
    writeln!(fixture, "</gameList>")?;
    fixture.flush()?;
    drop(fixture);
    let mut bytes = Vec::new();
    // Deterministic high-entropy RGB gives the full path a real ~43 KiB
    // WebP without a network fetch or a private asset. Preserve old sweeps.
    let (w, h) = if full { (128, 112) } else { (1, 1) };
    let mut seed = 17u32;
    let pixels: Vec<_> = (0..w * h * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        })
        .collect();
    image_webp::WebPEncoder::new(&mut bytes).encode(&pixels, w, h, image_webp::ColorType::Rgb8)?;
    let expected_art = bytes.clone();
    let system = System::new(gb.clone(), catalog.data_dir().into());
    let selected = Game::new(gb.join(format!("{:05}.gb", count - 1)), system.into());
    let setup = setup.elapsed();
    #[cfg(feature = "sqlite-bench")]
    let catalog = {
        let mut catalog = catalog;
        if flat {
            let start = Instant::now();
            catalog.import_sqlite_sweep(&home, backend)?;
            println!("SQLite {backend} import + reopen={:.3?}", start.elapsed());
        }
        catalog
    };
    let before = acquisition_stats::snapshot();
    let start = Instant::now();
    #[cfg(feature = "sqlite-catalog")]
    let catalog = if backend == "working" {
        let state = home.path().join("working");
        fs::create_dir(&state)?;
        Catalog::open_working(root.clone(), Default::default(), &state)?
    } else {
        catalog
    };
    let mut service = Service::with_provider(
        catalog.clone(),
        root.clone(),
        home.path().into(),
        vec!["gb".into()].into(),
        Mode::Jobs,
        Local(bytes),
        Duration::ZERO,
        Duration::ZERO,
    )?;
    let id = service
        .download(Scope::System("gb".into()))?
        .recv_timeout(Duration::from_secs(10))??;
    let mut probed = false;
    let mut selected_at: Option<Instant> = None;
    let mut text_at = None;
    let mut artwork_at = None;
    let mut latencies = Vec::new();
    loop {
        if let Some(error) = service.error() {
            return Err(io::Error::from(error).into());
        }
        for change in service.changes() {
            if change.path == selected.path
                && let Some(at) = selected_at
            {
                if change.descriptions.is_some() {
                    text_at = Some(at.elapsed());
                }
                if change.artwork {
                    artwork_at = Some(at.elapsed());
                }
            }
        }
        let progress = service.progress().into_iter().find(|p| p.id == id).unwrap();
        if !probed && progress.discovered >= count / 4 {
            probed = true;
            selected_at = Some(Instant::now());
            service.viewport(vec![selected.clone()]);
        }
        if let Some(at) = selected_at
            && !service.pending()
        {
            latencies.push(at.elapsed());
            selected_at = None;
            let activity = Instant::now();
            catalog.set_favorite(&selected, true)?;
            latencies.push(activity.elapsed());
            let activity = Instant::now();
            catalog.record_play(&selected, SystemTime::now())?;
            latencies.push(activity.elapsed());
        }
        if progress.status == Status::Finished && selected_at.is_none() {
            assert!(
                probed
                    && progress.discovered == count
                    && progress.downloaded + progress.present == count
                    && progress.discovery_errors == 0,
                "{progress:?}"
            );
            break;
        }
        if start.elapsed() > Duration::from_secs(1800) {
            return Err("sweep exceeded 30 minutes".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let drained = start.elapsed();
    service.finish_sweep()?;
    #[cfg(feature = "sqlite-bench")]
    let commits = flat.then(|| catalog.flush_sqlite_sweep()).transpose()?;
    // Include all publication and the final WAL checkpoint. Verify the
    // portable files through a fresh XML-only catalog after stopping the clock.
    #[cfg(feature = "sqlite-catalog")]
    if backend == "working" {
        catalog.flush_working()?;
    }
    let catalog = if full {
        drop(catalog);
        Catalog::new(root, Default::default())
    } else {
        catalog
    };
    let elapsed = start.elapsed();
    if full {
        println!(
            "{backend} through close={elapsed:.3?}; final drain + close={:.3?}; artwork={} bytes/image",
            elapsed - drained,
            expected_art.len()
        );
        #[cfg(feature = "sqlite-catalog")]
        if backend == "working" {
            if home
                .path()
                .join("working/catalog.sqlite-wal")
                .try_exists()?
            {
                return Err("working WAL still present after close".into());
            }
            let (commits, frames, checks) = acquisition_stats::wal_writes();
            println!(
                "WAL commits={commits}, frames={frames}, automatic checkpoints={checks}; closed database={} bytes",
                home.path().join("working/catalog.sqlite").metadata()?.len()
            );
        }
    }
    #[cfg(feature = "sqlite-bench")]
    if let Some((text, cleanup, activity, cleared)) = commits {
        assert_eq!(activity, 2);
        assert_eq!(cleared, if mode == "empty" { count } else { 0 });
        println!(
            "SQLite write transactions={} (text={text}, cleanup-only={cleanup}, activity={activity}); artwork receipts cleared={cleared}",
            text + cleanup + activity
        );
    }
    let (scans, bytes, writes, wait) = acquisition_stats::snapshot();
    let (scans, bytes) = (scans - before.0, bytes - before.1);
    let peak = PEAK_QUEUED.load(Ordering::Relaxed);
    println!(
        "{mode} {count}: {elapsed:.3?}; XML passes={scans}, parsed={bytes} bytes, replacements={writes}, peak queue={peak}, activity lock wait max={wait:.3?}, selection/favorite/play={latencies:.3?}"
    );
    if let (Some(text), Some(art)) = (text_at, artwork_at) {
        println!("selected text={text:.3?}; selected artwork={art:.3?}");
    }
    let (calls, staged, digested) = acquisition_stats::storage();
    println!(
        "setup={setup:.3?}; XML output={calls} writes, {staged} bytes; coarse stamp hashing={digested} bytes"
    );
    #[cfg(feature = "sqlite-bench")]
    if flat {
        assert_eq!((scans, writes), (0, 0), "unexpected XML fallback");
        catalog.finish_sqlite_sweep(backend)?;
    }
    catalog.invalidate();
    let games = catalog.games(&["gb"]).collect::<io::Result<Vec<_>>>()?;
    assert_eq!(games.len(), count);
    for g in &games {
        assert_eq!(
            g.name,
            format!("Title {}", g.path.file_stem().unwrap().to_str().unwrap())
        );
        assert_eq!(g.metadata.description(), Some(description.as_str()));
    }
    assert!(games.iter().any(|g| g.path == selected.path
        && g.is_favorite()
        && g.play_count() == 1
        && g.last_played().is_some()));
    #[cfg(feature = "sqlite-bench")]
    if !full {
        search(&catalog, &games, backend)?;
    }
    let art = catalog.data_dir().join("downloaded_media/gb/miximages");
    if mode == "empty" {
        assert_eq!(fs::read_dir(&art)?.count(), count);
        if full {
            for i in 0..count {
                if fs::read(art.join(format!("{i:05}.webp")))? != expected_art {
                    return Err(format!("incorrect artwork {i}").into());
                }
            }
        }
    } else {
        assert!(!art.exists());
    }
    Ok(())
}

#[cfg(feature = "sqlite-bench")]
fn search(catalog: &Catalog, games: &[Game], backend: &str) -> Result<()> {
    // Same case-sensitive matches. Give XML its best case: scan a resident
    // list of titles, not a reload from disk per keystroke.
    let prefix = format!("Title {:05}", games.len() - 1);
    let prefix = &prefix[..prefix.len() - 1];
    for (label, pattern, prefix_only) in [
        ("prefix", format!("{prefix}*"), true),
        ("substring", "*99*".to_owned(), false),
    ] {
        let scan = || {
            games
                .iter()
                .filter(|g| {
                    if prefix_only {
                        g.name.starts_with(prefix)
                    } else {
                        g.name.contains("99")
                    }
                })
                .count()
        };
        let expected = scan();
        assert_ne!(expected, 0);
        let start = Instant::now();
        for _ in 0..25 {
            let matches = if backend == "xml" {
                std::hint::black_box(scan())
            } else {
                catalog.sqlite_sweep_matches(&pattern)?
            };
            assert_eq!(matches, expected);
        }
        println!(
            "{backend} {label} count={expected}, mean={:.3?}",
            start.elapsed() / 25
        );
    }
    Ok(())
}
