//! Opt-in live comparison of single and batched production requests.
mod meter;

use super::{Client, agent_config};
use meter::Meter;
use retroflux_library::Catalog;
use std::thread;
use std::time::Instant;
use std::{fs, io};

const NAMES: [&str; 10] = [
    "Tetris (World)",
    "Super Mario Land (World)",
    "Kirby's Dream Land (USA, Europe)",
    "Dr. Mario (World)",
    "Donkey Kong (World)",
    "Metroid II - Return of Samus (World)",
    "Wario Land - Super Mario Land 3 (World)",
    "Pokemon - Red Version (USA, Europe)",
    "Legend of Zelda, The - Link's Awakening (USA, Europe)",
    "Super Mario Land 2 - 6 Golden Coins (USA, Europe)",
];

struct Expected {
    title: String,
    image: blake3::Hash,
}

fn baseline(client: &mut Client) -> Result<Vec<Expected>, String> {
    NAMES
        .iter()
        .map(|stem| {
            let (data, path) = client
                .identify_games("gb", &[stem])
                .map_err(|_| format!("lookup failed for {stem}"))?
                .pop()
                .flatten()
                .ok_or_else(|| format!("no exact match for {stem}"))?;
            let path = path.ok_or_else(|| format!("no artwork for {stem}"))?;
            let bytes = client
                .artwork(&path)
                .map_err(|_| format!("image failed for {stem}"))?;
            Ok(Expected {
                title: data.name,
                image: blake3::hash(&bytes),
            })
        })
        .collect()
}

// /v1/identify returns one result per input, in order (Retroflux DB 1544218).
fn identify(
    client: &mut Client,
    batch: usize,
    expected: &[Expected],
) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for names in NAMES[..expected.len()].chunks(batch) {
        let answer = client
            .identify_games("gb", names)
            .map_err(|_| "identify request failed")?;
        for (result, name) in answer.into_iter().zip(names) {
            let (game, path) = result.ok_or_else(|| format!("no exact match for {name}"))?;
            if game.name != expected[paths.len()].title {
                return Err(format!("title mismatch for {name}"));
            }
            paths.push(path.ok_or_else(|| format!("no artwork for {name}"))?);
        }
    }
    Ok(paths)
}

fn images(
    client: &Client,
    paths: &[String],
    expected: &[Expected],
    workers: usize,
) -> Result<(), String> {
    thread::scope(|scope| {
        let mut jobs = Vec::new();
        for start in 0..workers {
            jobs.push(scope.spawn(move || {
                for i in (start..paths.len()).step_by(workers) {
                    let bytes = client
                        .artwork(&paths[i])
                        .map_err(|_| format!("image failed for {}", NAMES[i]))?;
                    if blake3::hash(&bytes) != expected[i].image {
                        return Err(format!("artwork mismatch for {}", NAMES[i]));
                    }
                }
                Ok(())
            }));
        }
        for job in jobs {
            job.join().map_err(|_| "image worker panicked")??;
        }
        Ok(())
    })
}

impl Meter {
    fn time<T>(
        &self,
        label: &str,
        run: impl FnOnce() -> Result<T, String>,
    ) -> Result<(T, f64), String> {
        let start = Instant::now();
        let output = run().map_err(|error| format!("{label}: {error}"))?;
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let (connections, bytes) = self.take();
        println!("{label:26} {ms:8.1} ms {bytes:8} HTTP bytes {connections:2} new connections");
        Ok((output, ms))
    }
}

#[test]
fn batch_checks_count_and_order_against_normal_lookups() {
    use ureq::{
        Body, SendBody,
        http::{Request, Response},
        middleware::MiddlewareNext,
    };
    let mut expected = Vec::new();
    let mut results = Vec::new();
    for name in ["First", "Second"] {
        let mut row = super::tests::identified()["results"][0].take();
        row["game"]["system"] = "gb".into();
        row["game"]["title"] = name.into();
        expected.push(Expected {
            title: name.into(),
            image: blake3::hash(&[]),
        });
        results.push(row);
    }
    let agent = agent_config()
        .middleware(move |request: Request<SendBody>, _: MiddlewareNext| {
            if request.uri().path() == "/v1/systems" {
                return Ok(Response::new(
                    Body::builder().data(r#"{"systems":[{"id":"gb","aliases":[]}]}"#),
                ));
            }
            let body: serde_json::Value =
                serde_json::from_reader(request.into_body().into_reader()).unwrap();
            let names = &body["roms"];
            assert_eq!(names[0]["name"], NAMES[0]);
            if names.as_array().unwrap().len() == 2 {
                assert_eq!(names[1]["name"], NAMES[1]);
            }
            let reply = serde_json::json!({"results":results});
            Ok(Response::new(Body::builder().data(reply.to_string())))
        })
        .build()
        .into();
    let mut client = Client {
        agent,
        systems: None,
    };
    client.load_systems().unwrap();
    assert_eq!(identify(&mut client, 2, &expected).unwrap().len(), 2);
    assert!(identify(&mut client, 1, &expected).is_err());
    expected.reverse();
    assert!(identify(&mut client, 2, &expected).is_err());
}

#[test]
fn batch_and_parallel_images_match_single_lookups_offline() {
    use ureq::{
        Body, SendBody,
        http::{Request, Response},
        middleware::MiddlewareNext,
    };
    let agent = agent_config()
        .middleware(move |request: Request<SendBody>, _: MiddlewareNext| {
            let body = match request.uri().path() {
                "/v1/systems" => Body::builder().data(r#"{"systems":[{"id":"gb","aliases":[]}]}"#),
                "/v1/identify" => {
                    let data: serde_json::Value =
                        serde_json::from_reader(request.into_body().into_reader()).unwrap();
                    let rows: Vec<_> = data["roms"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|rom| {
                            let mut row = super::tests::identified()["results"][0].take();
                            row["game"]["system"] = rom["system"].clone();
                            row["game"]["title"] = rom["name"].clone();
                            row
                        })
                        .collect();
                    Body::builder().data(serde_json::json!({"results":rows}).to_string())
                }
                "/images/ab/mix.webp" => Body::builder().data(super::tests::webp()),
                _ => panic!("unexpected request"),
            };
            Ok(Response::new(body))
        })
        .build()
        .into();
    let mut client = Client {
        agent,
        systems: None,
    };
    client.load_systems().unwrap();
    let mut expected = baseline(&mut client).unwrap();
    let paths = identify(&mut client, NAMES.len(), &expected).unwrap();
    assert_eq!(paths.len(), NAMES.len());
    images(&client, &paths, &expected, 3).unwrap();
    let home = system_job(client.clone()).unwrap();
    verify_job(home.path(), &expected).unwrap();
    expected[0].image = blake3::hash(&[]);
    assert!(images(&client, &paths, &expected, 1).is_err());
}

// Run a real system job, including discovery, receipt storage, grouped XML
// publication and image installation. Never point this at the user's library.
fn system_job(client: Client) -> io::Result<tempfile::TempDir> {
    use crate::{Mode, Scope, Service, Status};
    use std::time::Duration;

    let home = tempfile::tempdir()?;
    let root = home.path().join("roms");
    let system = root.join("gb");
    fs::create_dir_all(&system)?;
    for stem in NAMES {
        fs::write(system.join(format!("{stem}.gb")), [])?;
    }
    fs::create_dir(home.path().join("ES-DE"))?;
    let state = home.path().join("working");
    fs::create_dir(&state)?;
    let catalog = Catalog::open_working(root.clone(), Default::default(), &state)?;
    let service = Service::with_provider(
        catalog.clone(),
        root,
        home.path().into(),
        vec!["gb".into()].into(),
        Mode::Jobs,
        client,
        Duration::ZERO,
        Duration::from_secs(1),
    )?;
    let id = service
        .download(Scope::System("gb".into()))?
        .recv_timeout(Duration::from_secs(10))
        .map_err(io::Error::other)??;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(error) = service.error() {
            return Err(error.into());
        }
        if let Some(progress) = service
            .progress()
            .into_iter()
            .find(|p| p.id == id && p.status == Status::Finished)
        {
            if progress.downloaded != NAMES.len() {
                return Err(io::Error::other(format!("incomplete job: {progress:?}")));
            }
            break;
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(1));
    }
    service.finish_sweep()?;
    catalog.flush_working()?;
    drop(catalog);
    Ok(home)
}

// Check the portable handoff outside the timer, without the private database.
fn verify_job(home: &std::path::Path, expected: &[Expected]) -> io::Result<()> {
    let root = home.join("roms");
    let system = root.join("gb");
    let catalog = Catalog::new(root, Default::default());
    let games = catalog.games(&["gb"]).collect::<io::Result<Vec<_>>>()?;
    for (stem, expected) in NAMES.into_iter().zip(expected) {
        let image = catalog
            .data_dir()
            .join("downloaded_media/gb/miximages")
            .join(format!("{stem}.webp"));
        let path = system.join(format!("{stem}.gb"));
        if !games
            .iter()
            .any(|g| g.path == path && g.name == expected.title)
            || blake3::hash(&fs::read(image)?) != expected.image
        {
            return Err(io::Error::other(format!(
                "stored result mismatch for {stem}"
            )));
        }
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let meter = Meter::default();
    let mut client = Client {
        agent: meter.agent(agent_config().build()),
        systems: None,
    };
    let mut plain = Client {
        agent: meter.agent(agent_config().accept_encoding("identity").build()),
        systems: None,
    };
    println!("10 public GB titles • ureq • HTTP bytes include headers and framing, not TLS");
    for (label, agent) in [
        ("systems, gzip", &mut client),
        ("systems, identity", &mut plain),
    ] {
        meter.time(label, || {
            agent
                .load_systems()
                .map_err(|_| "system discovery failed".into())
        })?;
    }
    let (expected, _) = meter.time("10 normal lookups with art", || baseline(&mut client))?;
    let (paths, _) = meter.time("first batch of 10", || {
        identify(&mut client, NAMES.len(), &expected)
    })?;
    meter.time("first 3-worker image pass", || {
        images(&client, &paths, &expected, 3)
    })?;

    let mut requests = [
        ("1 title", client.clone(), 1, 1),
        ("3 titles in one", client.clone(), 3, 3),
        ("10 single requests", client.clone(), 10, 1),
        ("10 in one, gzip", client.clone(), 10, 10),
        ("10 in one, identity", plain, 10, 10),
    ];
    let downloads = [("10 images, 1 worker", 1), ("10 images, 3 workers", 3)];
    let mut samples = [[0.; 7]; 3];
    for (round, times) in samples.iter_mut().enumerate() {
        println!("Warm round {}", round + 1);
        // Rotate request order and alternate which download mode goes first.
        for offset in 0..requests.len() {
            let i = (round * 2 + offset) % requests.len();
            let (label, agent, count, batch) = &mut requests[i];
            let (results, ms) =
                meter.time(label, || identify(agent, *batch, &expected[..*count]))?;
            if paths[..*count] != results {
                return Err(format!("{label}: artwork URLs changed"));
            }
            times[i] = ms;
        }
        for offset in 0..downloads.len() {
            let i = (round + offset) % downloads.len();
            let (label, workers) = downloads[i];
            times[requests.len() + i] = meter
                .time(label, || images(&client, &paths, &expected, workers))?
                .1;
        }
    }
    let (home, _) = meter.time("SQLite job through close", || {
        system_job(client).map_err(|e| e.to_string())
    })?;
    verify_job(home.path(), &expected).map_err(|e| e.to_string())?;
    println!("Warm medians (titles and image hashes verified)");
    let labels = requests
        .iter()
        .map(|r| r.0)
        .chain(downloads.iter().map(|d| d.0));
    for (i, label) in labels.enumerate() {
        let mut times = samples.map(|s| s[i]);
        times.sort_by(f64::total_cmp);
        println!("{label:26} {:8.1} ms", times[1]);
    }
    Ok(())
}
