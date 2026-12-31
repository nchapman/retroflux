//! Live comparison only. Neither batching nor concurrent downloads are enabled in the launcher.
mod meter;

use super::{Client, agent_config};
use meter::Meter;
use std::thread;
use std::time::Instant;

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
            let data = client
                .lookup("gb", stem, || true)
                .map_err(|_| format!("lookup failed for {stem}"))?
                .ok_or_else(|| format!("no exact match for {stem}"))?;
            let bytes = data
                .artwork
                .ok_or_else(|| format!("no artwork for {stem}"))?;
            Ok(Expected {
                title: data.name,
                image: blake3::hash(&bytes),
            })
        })
        .collect()
}

// /v1/identify returns one result per input, in order (Retroflux DB 1544218).
fn identify(client: &Client, batch: usize, expected: &[Expected]) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for names in NAMES[..expected.len()].chunks(batch) {
        let answer = client
            .identify("gb", names)
            .map_err(|_| "identify request failed")?;
        if answer.results.len() != names.len() {
            return Err("wrong number of identifications".into());
        }
        for (result, name) in answer.results.into_iter().zip(names) {
            let game = result
                .exact("gb")
                .ok_or_else(|| format!("no exact match for {name}"))?;
            if game.title != expected[paths.len()].title {
                return Err(format!("title mismatch for {name}"));
            }
            paths.push(
                game.artwork_path()
                    .ok_or_else(|| format!("no artwork for {name}"))?
                    .to_owned(),
            );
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
    let client = Client {
        agent,
        systems: None,
    };
    assert_eq!(identify(&client, 2, &expected).unwrap().len(), 2);
    assert!(identify(&client, 1, &expected).is_err());
    expected.reverse();
    assert!(identify(&client, 2, &expected).is_err());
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
        identify(&client, NAMES.len(), &expected)
    })?;
    meter.time("first 3-worker image pass", || {
        images(&client, &paths, &expected, 3)
    })?;

    let requests = [
        ("1 title", &client, 1, 1),
        ("3 titles in one", &client, 3, 3),
        ("10 single requests", &client, 10, 1),
        ("10 in one, gzip", &client, 10, 10),
        ("10 in one, identity", &plain, 10, 10),
    ];
    let downloads = [("10 images, 1 worker", 1), ("10 images, 3 workers", 3)];
    let mut samples = [[0.; 7]; 3];
    for (round, times) in samples.iter_mut().enumerate() {
        println!("Warm round {}", round + 1);
        // Rotate request order and alternate which download mode goes first.
        for offset in 0..requests.len() {
            let i = (round * 2 + offset) % requests.len();
            let (label, agent, count, batch) = requests[i];
            let (results, ms) = meter.time(label, || identify(agent, batch, &expected[..count]))?;
            if paths[..count] != results {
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
