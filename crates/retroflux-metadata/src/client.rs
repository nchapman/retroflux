//! Synchronous Retroflux DB client owned by the metadata worker.
use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use retroflux_library::Enrichment;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;
use ureq::{Agent, Body, http::Response};

use crate::{Match, raster};

#[cfg(feature = "metadata-bench")]
pub(crate) mod bench;

const ORIGIN: &str = "https://db.retroflux.io";
const MAX_JSON: u64 = 1024 * 1024;

// Cloning ureq::Agent shares its HTTPS connection pool across the image workers.
#[derive(Clone)]
pub(crate) struct Client {
    agent: Agent,
    systems: Option<Arc<Systems>>,
}

fn agent_config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .max_idle_age(Duration::from_secs(60))
}

impl Default for Client {
    fn default() -> Self {
        Self {
            agent: agent_config().build().into(),
            systems: None,
        }
    }
}

impl Client {
    /// Retroflux DB 1544218, schema/openapi.yaml: one result per ROM, in input order.
    /// Keep slots for invalid stems, but never send paths to the provider.
    pub(crate) fn identify_games(
        &mut self,
        system: &str,
        stems: &[&str],
    ) -> Result<Vec<Option<Match>>, ()> {
        let mut matches: Vec<_> = stems.iter().map(|_| None).collect();
        let mut slots = Vec::new();
        let mut names = Vec::new();
        for (slot, &stem) in matches.iter_mut().zip(stems) {
            if stem.len() <= 255 && !stem.trim().is_empty() && !stem.contains(['/', '\\', '\0']) {
                slots.push(slot);
                names.push(stem);
            }
        }
        if names.is_empty() {
            return Ok(matches);
        }
        // System discovery is a separate scheduling turn. Never issue a
        // filename-bearing request as a continuation of a cold GET.
        let Some(id) = self.systems.as_ref().ok_or(())?.resolve(system) else {
            return Ok(matches);
        };
        let answer = self.identify(id, &names)?;
        if answer.results.len() != slots.len() {
            return Err(());
        }
        for (slot, result) in slots.into_iter().zip(answer.results) {
            if let Some(game) = result.exact(id) {
                let path = game.artwork_path().map(str::to_owned);
                *slot = Some((game.enrichment(), path));
            }
        }
        Ok(matches)
    }

    pub(super) fn load_systems(&mut self) -> Result<(), ()> {
        if self.systems.is_some() {
            return Ok(());
        }
        let response = self.agent.get(format!("{ORIGIN}/v1/systems")).call();
        self.systems = Some(Arc::new(
            serde_json::from_slice(&read(response, MAX_JSON)?).map_err(|_| ())?,
        ));
        Ok(())
    }

    fn identify(&self, system: &str, stems: &[&str]) -> Result<Answer, ()> {
        let roms: Vec<_> = stems
            .iter()
            .map(|stem| json!({"system":system,"name":stem}))
            .collect();
        let request = json!({"roms": roms});
        let response = self
            .agent
            .post(format!("{ORIGIN}/v1/identify"))
            .header("Content-Type", "application/json")
            .send(request.to_string());
        serde_json::from_slice(&read(response, MAX_JSON)?).map_err(|_| ())
    }

    pub(crate) fn artwork(&self, path: &str) -> Result<Vec<u8>, ()> {
        if !safe_path(path) {
            return Err(());
        }
        // WebP is already compressed. Reserve gzip for the JSON endpoints.
        let response = self
            .agent
            .get(format!("{ORIGIN}{path}"))
            .header("Accept-Encoding", "identity")
            .call();
        let bytes = read(response, raster::MAX_FILE)?;
        if !raster::valid_webp_download(&bytes) {
            return Err(());
        }
        Ok(bytes)
    }
}

fn read(response: Result<Response<Body>, ureq::Error>, limit: u64) -> Result<Vec<u8>, ()> {
    let mut response = response.map_err(|_| ())?;
    if response.status() != 200 {
        return Err(());
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| ())
}

#[derive(Deserialize)]
struct Systems {
    systems: Vec<System>,
}

#[derive(Deserialize)]
struct System {
    id: String,
    aliases: Vec<String>,
}

impl Systems {
    fn resolve(&self, name: &str) -> Option<&str> {
        let mut matches = self
            .systems
            .iter()
            .filter(|s| s.id == name || s.aliases.iter().any(|a| a == name));
        let system = matches.next()?;
        matches.next().is_none().then_some(&system.id)
    }
}

#[derive(Deserialize)]
struct Answer {
    results: Vec<Identification>,
}

#[derive(Deserialize)]
struct Identification {
    identified_by: Option<String>,
    candidates: Vec<IgnoredAny>,
    game: Option<Game>,
}

impl Identification {
    fn exact(self, system: &str) -> Option<Game> {
        if self.identified_by.as_deref() != Some("name") || !self.candidates.is_empty() {
            return None;
        }
        self.game
            .filter(|game| game.system == system && !game.title.trim().is_empty())
    }
}

#[derive(Deserialize)]
struct Game {
    system: String,
    title: String,
    description: Option<Description>,
    developer: Option<String>,
    publisher: Option<String>,
    genres: Vec<String>,
    max_players: Option<i64>,
    rating: Option<f32>,
    release_date: Option<String>,
    images: Vec<Image>,
}

#[derive(Deserialize)]
struct Description {
    text: String,
}

#[derive(Deserialize)]
struct Image {
    kind: String,
    files: Files,
}

#[derive(Deserialize)]
struct Files {
    small: Option<ImageFile>,
}

#[derive(Deserialize)]
struct ImageFile {
    url: String,
}

impl Game {
    fn artwork_path(&self) -> Option<&str> {
        ["mix", "screenshot", "title_screen", "box_front"]
            .into_iter()
            .find_map(|kind| {
                self.images
                    .iter()
                    .filter(|image| image.kind == kind)
                    .filter_map(|image| Some(image.files.small.as_ref()?.url.as_str()))
                    .find(|path| safe_path(path))
            })
    }

    fn enrichment(self) -> Enrichment {
        let genre = self.genres.join(", ");
        Enrichment {
            name: self.title,
            description: self.description.map(|d| d.text),
            developer: self.developer,
            publisher: self.publisher,
            genre: (!genre.is_empty()).then_some(genre),
            players: self.max_players.filter(|&n| n > 0).map(|n| n.to_string()),
            rating: self.rating.filter(|n| (0.0..=1.0).contains(n)),
            release_date: self.release_date.as_deref().and_then(release_date),
            artwork: None,
        }
    }
}

pub(crate) fn safe_path(path: &str) -> bool {
    let Some((prefix, file)) = path
        .strip_prefix("/images/")
        .and_then(|p| p.strip_suffix(".webp"))
        .and_then(|p| p.split_once('/'))
    else {
        return false;
    };
    prefix.len() == 2
        && prefix.bytes().all(|b| b.is_ascii_hexdigit())
        && !file.is_empty()
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn release_date(date: &str) -> Option<String> {
    let full = match date.len() {
        4 => format!("{date}-01-01"),
        7 => format!("{date}-01"),
        10 => date.to_owned(),
        _ => return None,
    };
    let date = NaiveDate::parse_from_str(&full, "%Y-%m-%d").ok()?;
    (date.to_string() == full).then(|| date.format("%Y%m%dT000000").to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::Value;
    use ureq::{SendBody, http::Request, middleware::MiddlewareNext};

    use super::*;

    #[test]
    fn cold_requests_recheck_consumers_after_system_discovery() {
        use crate::{Mode, Scope, Service, Status};
        use std::sync::{Mutex, mpsc};
        use std::{fs, time::Instant};
        for shared in [false, true] {
            let base = tempfile::tempdir().unwrap();
            let root = base.path().join("roms");
            for (system, name) in [("gb", "First"), ("nes", "Next")] {
                fs::create_dir_all(root.join(system)).unwrap();
                fs::write(root.join(system).join(format!("{name}.{system}")), []).unwrap();
            }
            let catalog = retroflux_library::Catalog::new(root.clone(), Default::default());
            let first = catalog
                .games(&["*"])
                .find_map(|g| g.ok().filter(|g| g.system.id == "gb"))
                .unwrap();
            let (started, start_rx) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            let timeout = Duration::from_secs(5);
            let posts = Arc::new(Mutex::new(vec![]));
            let seen = posts.clone();
            let agent = Agent::config_builder()
                .middleware(move |req: Request<SendBody>, _: MiddlewareNext| {
                    let data = if req.method() == "GET" {
                        started.send(()).unwrap();
                        release_rx.lock().unwrap().recv_timeout(timeout).unwrap();
                        json!({"systems":[{"id":"gb","aliases":[]},{"id":"nes","aliases":[]}]})
                    } else {
                        let data: Value =
                            serde_json::from_reader(req.into_body().into_reader()).unwrap();
                        seen.lock()
                            .unwrap()
                            .push(data["roms"][0]["name"].as_str().unwrap().to_owned());
                        json!({"results":[{"identified_by":null,"game":null,"candidates":[]}]})
                    };
                    Ok(Response::new(Body::builder().data(data.to_string())))
                })
                .build()
                .into();
            let mut service = Service::with_provider(
                catalog,
                root,
                base.path().into(),
                vec!["*".to_owned()].into(),
                Mode::Jobs,
                Client {
                    agent,
                    systems: None,
                },
                Duration::ZERO,
                Duration::ZERO,
            )
            .unwrap();
            let ack = |reply: crate::Reply| reply.recv_timeout(timeout).unwrap().unwrap();
            let job = ack(service.download(Scope::System("gb".into())).unwrap());
            start_rx.recv_timeout(timeout).unwrap();
            if shared {
                service.viewport(vec![first]);
            }
            ack(service.cancel(job).unwrap());
            let next = ack(service.download(Scope::System("nes".into())).unwrap());
            release.send(()).unwrap();
            let start = Instant::now();
            while !service
                .progress()
                .iter()
                .any(|p| p.id == next && p.status == Status::Finished)
                || service.pending()
            {
                assert!(start.elapsed() < timeout);
                std::thread::yield_now();
            }
            let expected = if shared {
                vec!["First", "Next"]
            } else {
                vec!["Next"]
            };
            assert_eq!(*posts.lock().unwrap(), expected);
        }
    }

    pub(super) fn identified() -> Value {
        json!({"results": [{"identified_by":"name", "candidates":[], "game":{
            "system":"snes", "title":"Example", "description":{"text":"A game."},
            "developer":"Studio", "publisher":"Press", "genres":["Puzzle", "Action"],
            "max_players":2, "rating":0.75, "release_date":"1994-03",
            "images":[
                {"kind":"box_front", "files":{"small":{"url":"/images/00/box.webp"}}},
                {"kind":"mix", "files":{"large":{"url":"/images/01/large.webp"}}},
                {"kind":"mix", "files":{"small":{"url":"/images/ab/mix.webp"}}}
            ]
        }}]})
    }

    // Intercept before the transport, with no sockets or resolver involved.
    fn mock(status: u16, artwork: Vec<u8>) -> Client {
        let calls = AtomicUsize::new(0);
        let agent = Agent::config_builder()
            .middleware(move |req: Request<SendBody>, _: MiddlewareNext| {
                let url = req.uri().to_string();
                let body = match calls.fetch_add(1, Ordering::Relaxed) {
                    0 => {
                        assert_eq!(req.method(), "GET");
                        assert_eq!(url, "https://db.retroflux.io/v1/systems");
                        json!({"systems":[{"id":"snes", "aliases":["sfc"]}]}).to_string()
                    }
                    1 => {
                        assert_eq!(req.method(), "POST");
                        assert_eq!(url, "https://db.retroflux.io/v1/identify");
                        assert_eq!(req.headers()["Content-Type"], "application/json");
                        let data: Value =
                            serde_json::from_reader(req.into_body().into_reader()).unwrap();
                        assert_eq!(
                            data,
                            json!({"roms":[{"system":"snes", "name":"Example (World)"}]})
                        );
                        identified().to_string()
                    }
                    2 => {
                        assert_eq!(req.method(), "GET");
                        assert_eq!(url, "https://db.retroflux.io/images/ab/mix.webp");
                        assert_eq!(req.headers()["Accept-Encoding"], "identity");
                        return Ok(Response::builder()
                            .status(status)
                            .body(Body::builder().data(artwork.clone()))
                            .unwrap());
                    }
                    _ => panic!("unexpected request"),
                };
                Ok(Response::new(Body::builder().data(body)))
            })
            .build()
            .into();
        Client {
            agent,
            systems: None,
        }
    }

    pub(super) fn webp() -> Vec<u8> {
        let mut bytes = Vec::new();
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&[1, 2, 3], 1, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn gzip_responses_reuse_the_connection_and_limit_decoded_bytes() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        // Middleware runs before ureq negotiates encoding. Exercise the wire
        // protocol on one loopback connection, never through a system proxy.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let timeout = Duration::from_secs(5);
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(listener);
            stream.set_read_timeout(Some(timeout)).unwrap();
            let mut socket = BufReader::new(stream);
            // gzip of 256 spaces followed by an empty JSON object.
            let body = [
                31, 139, 8, 0, 0, 0, 0, 0, 2, 19, 83, 80, 24, 217, 160, 186, 22, 0, 166, 81, 131,
                117, 2, 1, 0, 0,
            ];
            for _ in 0..2 {
                let mut gzip = false;
                loop {
                    let mut line = String::new();
                    assert_ne!(socket.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    gzip |= line
                        .to_ascii_lowercase()
                        .starts_with("accept-encoding: gzip");
                }
                assert!(gzip, "missing gzip negotiation");
                let stream = socket.get_mut();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        let agent: Agent = agent_config()
            .https_only(false)
            .proxy(None)
            .timeout_global(Some(timeout))
            .build()
            .into();
        let bytes = read(agent.get(&url).call(), MAX_JSON).unwrap();
        assert_eq!(bytes, format!("{}{{}}", " ".repeat(256)).as_bytes());
        let response = agent.get(&url).call().unwrap();
        assert!(read(Ok(response), 128).is_err());
        server.join().unwrap();
    }

    #[test]
    fn caches_systems_and_sends_only_canonical_id_and_stem() {
        let bytes = webp();
        let mut client = mock(200, bytes.clone());
        let worker = client.clone();
        for stem in ["folder/file", "folder\\file", "", &"x".repeat(256)] {
            assert!(client.identify_games("sfc", &[stem]).unwrap()[0].is_none());
        }
        client.load_systems().unwrap();
        assert!(client.identify_games("unknown", &["Example"]).unwrap()[0].is_none());
        let (game, path) = client
            .identify_games("sfc", &["Example (World)"])
            .unwrap()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(game.name, "Example");
        assert_eq!(game.description.as_deref(), Some("A game."));
        assert_eq!(game.developer.as_deref(), Some("Studio"));
        assert_eq!(game.publisher.as_deref(), Some("Press"));
        assert_eq!(game.genre.as_deref(), Some("Puzzle, Action"));
        assert_eq!(game.players.as_deref(), Some("2"));
        assert_eq!(game.rating, Some(0.75));
        assert_eq!(game.release_date.as_deref(), Some("19940301T000000"));
        assert!(game.artwork.is_none());
        assert_eq!(worker.artwork(&path.unwrap()).unwrap(), bytes);
    }

    fn first(answer: Value) -> Identification {
        serde_json::from_value::<Answer>(answer)
            .unwrap()
            .results
            .remove(0)
    }

    #[test]
    fn batch_preserves_slots_and_rejects_wrong_cardinality() {
        for count in [2, 3, 4] {
            let agent = agent_config()
                .middleware(move |req: Request<SendBody>, _: MiddlewareNext| {
                    if req.uri().path() == "/v1/systems" {
                        return Ok(Response::new(
                            Body::builder()
                                .data(r#"{"systems":[{"id":"snes","aliases":["sfc"]}]}"#),
                        ));
                    }
                    assert_eq!(req.uri().path(), "/v1/identify");
                    let data: Value =
                        serde_json::from_reader(req.into_body().into_reader()).unwrap();
                    assert_eq!(
                        data,
                        json!({"roms":[
                            {"system":"snes","name":"First"},
                            {"system":"snes","name":"Unknown"},
                            {"system":"snes","name":"Last"}
                        ]})
                    );
                    let mut rows = vec![identified()["results"][0].clone(); count];
                    rows[1] = json!({"identified_by":null,"game":null,"candidates":[]});
                    if count >= 3 {
                        rows[2]["game"]["title"] = json!("Last");
                        rows[2]["game"]["images"] = json!([]);
                    }
                    Ok(Response::new(
                        Body::builder().data(json!({"results": rows}).to_string()),
                    ))
                })
                .build()
                .into();
            let mut client = Client {
                agent,
                systems: None,
            };
            client.load_systems().unwrap();
            let result =
                client.identify_games("sfc", &["First", "private/path", "Unknown", "Last"]);
            if count != 3 {
                assert!(result.is_err());
                continue;
            }
            let rows = result.unwrap();
            assert_eq!(rows.len(), 4);
            let (game, path) = rows[0].as_ref().unwrap();
            assert_eq!(game.name, "Example");
            assert_eq!(path.as_deref(), Some("/images/ab/mix.webp"));
            assert!(game.artwork.is_none());
            assert!(rows[1].is_none() && rows[2].is_none());
            let (game, path) = rows[3].as_ref().unwrap();
            assert_eq!(game.name, "Last");
            assert!(path.is_none());
        }
    }

    #[test]
    fn rejects_ambiguous_or_non_name_results() {
        for (key, value) in [
            ("identified_by", json!("similar")),
            ("identified_by", json!("shortened")),
            ("identified_by", json!("sha1")),
            ("identified_by", Value::Null),
            ("candidates", json!([{"id":1}])),
            ("game", Value::Null),
        ] {
            let mut answer = identified();
            answer["results"][0][key] = value;
            assert!(first(answer).exact("snes").is_none());
        }
        assert!(first(identified()).exact("nes").is_none());
        let systems: Systems = serde_json::from_value(json!({"systems":[
            {"id":"a", "aliases":["b"]}, {"id":"b", "aliases":[]}
        ]}))
        .unwrap();
        assert_eq!(systems.resolve("b"), None);
    }

    #[test]
    fn artwork_checks_structure_but_leaves_pixel_decoding_to_display() {
        let mut bytes = webp();
        assert_eq!(&bytes[12..16], b"VP8L");
        bytes[25..].fill(0); // Keep the lossless header, corrupt the compressed stream.
        assert!(raster::decode(&bytes, raster::MAX_SIDE, |_, _| None).is_none());
        let mut client = mock(200, bytes.clone());
        client.load_systems().unwrap();
        client.identify_games("snes", &["Example (World)"]).unwrap();
        assert_eq!(client.artwork("/images/ab/mix.webp").unwrap(), bytes);
    }

    #[test]
    fn failed_artwork_is_separate_from_identification() {
        assert_eq!(Client::default().agent.config().max_redirects(), 0);
        for (status, bytes) in [(200, b"RIFFinvalid".to_vec()), (302, webp()), (503, webp())] {
            let mut client = mock(status, bytes);
            client.load_systems().unwrap();
            let (_, path) = client
                .identify_games("snes", &["Example (World)"])
                .unwrap()
                .pop()
                .unwrap()
                .unwrap();
            assert!(client.artwork(&path.unwrap()).is_err());
        }
        let response = Response::new(Body::builder().data("too many"));
        assert!(read(Ok(response), 3).is_err());
    }

    #[test]
    fn only_local_small_webp_paths_are_eligible() {
        let client = mock(200, webp());
        for path in [
            "https://other.example/a.webp",
            "//other.example/a.webp",
            "/images/ab/../a.webp",
            "/images/ab/a%2fb.webp",
            "/images/ab/a\\b.webp",
            "/images/ab/a?x.webp",
            "/images/ab/a.png",
        ] {
            assert!(!safe_path(path));
            assert!(client.artwork(path).is_err());
        }
        let mut game = first(identified()).exact("snes").unwrap();
        game.images[2].files.small.as_mut().unwrap().url = "//other.example/a.webp".into();
        assert_eq!(game.artwork_path(), Some("/images/00/box.webp"));
    }

    #[test]
    fn dates_default_to_first_month_and_day_and_must_exist() {
        assert_eq!(release_date("1994").as_deref(), Some("19940101T000000"));
        assert_eq!(
            release_date("2000-02-29").as_deref(),
            Some("20000229T000000")
        );
        assert_eq!(release_date("1994-02-29"), None);
        assert_eq!(release_date("1994-13"), None);
    }
}
