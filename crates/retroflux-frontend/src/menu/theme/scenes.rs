//! The compiler and its source cache live on one worker. A miss requests the
//! current viewport, never a job per library entry. At most one batch is in
//! flight, so scrolling cannot build a backlog of stale filesystem reads.
use std::collections::VecDeque;
use std::sync::{Arc, mpsc};

use retroflux_browser::{Counts, Survey};
use retroflux_theme::{Element, Settings, Theme};

use super::data::{Key, Page};

fn diagnostic(system: &str, error: &str) -> String {
    format!("Theme for {system:?}: {}", error.escape_debug())
}

#[test]
fn diagnostics_escape_control_characters_from_folder_names_and_expanded_paths() {
    let line = diagnostic("GB\n\x1b[2K", "absent\n\x1b[2K/path");
    assert!(line.contains("GB"));
    assert!(!line.chars().any(char::is_control));
}

#[derive(Clone)]
pub(super) struct Scene {
    pub layers: Vec<Element>,
    pub sounds: Vec<Element>,
    pub primary: usize,
    pub transitions: retroflux_theme::Profile,
    pub counts: Option<Counts>,
    needs_counts: bool,
    media_fallback: bool,
}

fn depth(e: &Element) -> f32 {
    e.float("zIndex").unwrap_or(match e.kind.as_str() {
        "image" | "video" => 30.,
        "animation" | "badges" => 35.,
        "text" | "datetime" => 40.,
        "gamelistinfo" | "rating" => 45.,
        "carousel" | "grid" | "textlist" => 50.,
        _ => f32::INFINITY,
    })
}

fn compile(
    theme: &mut Theme,
    key: &Key,
    defaults: &Settings,
    aspect: f32,
) -> Result<Option<Scene>, retroflux_theme::Error> {
    let mut settings = defaults.clone();
    settings.collection = key.collection;
    settings.system_name.get_or_insert_with(|| key.id.clone());
    let folder = if key.collection == retroflux_theme::Collection::Custom
        && !theme.has_system_theme(&key.theme)
    {
        "custom-collections"
    } else {
        &key.theme
    };
    let compiled = theme.compile(folder, &key.name, &settings, aspect)?;
    let media_fallback = compiled.selection.variant != compiled.selection.gamelist_variant;
    let transitions = compiled.transitions.clone();
    let sounds = compiled
        .view("all")
        .iter()
        .filter(|e| e.kind == "sound")
        .cloned()
        .collect();
    let mut layers = compiled.into_browser_view(key.systems);
    let mut found = false;
    layers.retain(|e| {
        if e.is_primary() {
            return !std::mem::replace(&mut found, true);
        }
        e.boolean("visible") != Some(false) && e.string("scope") != Some("none")
    });
    layers.sort_by(|a, b| depth(a).total_cmp(&depth(b)));
    Ok(layers
        .iter()
        .position(Element::is_primary)
        .map(|primary| Scene {
            counts: None,
            media_fallback,
            sounds,
            needs_counts: layers.iter().any(|e| {
                e.kind == "gamelistinfo"
                    || e.string("systemdata")
                        .is_some_and(|field| field.starts_with("gamecount"))
            }),
            layers,
            primary,
            transitions,
        }))
}

struct Batch {
    aspect: f32,
    keys: Vec<Key>,
    revision: u64,
    survey: Option<(Key, Survey, bool)>,
}

type Cached = (Key, Option<Arc<Scene>>);

type Replies = (f32, u64, Vec<(Key, Reply)>);

enum Reply {
    Compiled(Option<Arc<Scene>>),
    Counts(Option<Counts>),
}

// Keep enough distinct system cards to cover a 30-item carousel plus its guards.
const CAPACITY: usize = 40;

pub(super) struct Scenes {
    cache: VecDeque<Cached>,
    wanted: Vec<Key>,
    requested: usize,
    waiting: bool,
    aspect: f32,
    revision: u64,
    probe_media: bool,
    stale_probe: bool,
    active_fallback: bool,
    repaint: bool,
    requests: mpsc::SyncSender<Batch>,
    replies: mpsc::Receiver<Replies>,
    pub in_flight: bool,
    failed: bool,
}

impl Scenes {
    pub fn new(mut theme: Theme, settings: Settings, wake: super::Wake) -> std::io::Result<Self> {
        // Only the selected variant can trigger a scan. An explicit host
        // override bypasses filesystem detection.
        let variants = &theme.capabilities().variants;
        let mut kinds = Vec::new();
        if settings.available_media.is_none()
            && let Some(variant) = variants
                .iter()
                .find(|v| v.choice.name == settings.variant)
                .or(variants.first())
        {
            if let Some((_, media)) = &variant.no_media {
                kinds.clone_from(media);
            }
            if variant.no_videos.is_some() && !kinds.iter().any(|kind| kind == "video") {
                kinds.push("video".into());
            }
        }
        let probe_media = !kinds.is_empty();
        let (requests, rx) = mpsc::sync_channel::<Batch>(1);
        let (tx, replies) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("retroflux-theme".into())
            .spawn(move || {
                while let Ok(Batch {
                    aspect,
                    keys,
                    revision,
                    mut survey,
                }) = rx.recv()
                {
                    let batch = keys
                        .into_iter()
                        .map(|key| {
                            let mut settings = settings.clone();
                            if survey.as_ref().is_some_and(|(active, ..)| *active == key)
                                && let Some((_, request, needs_counts)) = survey.take()
                            {
                                // Counts bind to the already compiled variant. Do not
                                // probe media again or rebuild the scene with defaults.
                                let media = if needs_counts { &[][..] } else { &kinds };
                                let summary = request
                                    .run(media, needs_counts)
                                    .inspect_err(|error| {
                                        retroflux_core::log!(
                                            "{}",
                                            diagnostic(
                                                &key.name,
                                                &format!("library survey failed: {}", error.kind())
                                            )
                                        );
                                    })
                                    .ok();
                                if needs_counts {
                                    return (key, Reply::Counts(summary.and_then(|s| s.counts)));
                                }
                                settings.available_media = summary.map(|s| s.media);
                            }
                            let scene = match compile(&mut theme, &key, &settings, aspect) {
                                Ok(scene) => scene.map(Arc::new),
                                Err(error) => {
                                    retroflux_core::log!(
                                        "{}",
                                        diagnostic(&key.name, &error.to_string())
                                    );
                                    None
                                }
                            };
                            (key, Reply::Compiled(scene))
                        })
                        .collect();
                    if tx.send((aspect, revision, batch)).is_err() {
                        break;
                    }
                    wake.post();
                }
            })?;
        Ok(Self {
            cache: VecDeque::new(),
            wanted: Vec::new(),
            requested: 0,
            waiting: false,
            aspect: 0.,
            revision: 0,
            probe_media,
            stale_probe: false,
            active_fallback: false,
            repaint: false,
            requests,
            replies,
            in_flight: false,
            failed: false,
        })
    }

    // Metadata binds at paint time. Only media fallback variants depend on
    // a negative library survey, which may still be in flight.
    pub fn retry_media(&mut self) {
        if self.probe_media {
            // An offscreen download can change the variant for the entire page.
            self.repaint |= std::mem::take(&mut self.active_fallback);
            self.cache.retain(|(key, scene)| {
                key.systems || scene.as_ref().is_some_and(|s| !s.media_fallback)
            });
            self.stale_probe = self.in_flight;
        }
    }

    pub fn update(&mut self) -> bool {
        let repaint = std::mem::take(&mut self.repaint) && self.requested != 0;
        if !self.in_flight {
            return repaint;
        }
        match self.replies.try_recv() {
            Ok((aspect, revision, scenes)) => {
                if aspect == self.aspect && revision == self.revision {
                    for (key, reply) in scenes {
                        match reply {
                            Reply::Compiled(scene) => {
                                self.cache.retain(|(k, _)| *k != key);
                                self.cache.push_front((key, scene));
                            }
                            Reply::Counts(counts) => {
                                if let Some((_, Some(scene))) =
                                    self.cache.iter_mut().find(|(k, _)| *k == key)
                                {
                                    let scene = Arc::make_mut(scene);
                                    scene.counts = counts;
                                    // Cache failures until refresh too, avoiding a busy loop.
                                    scene.needs_counts = false;
                                }
                            }
                        }
                    }
                    self.cache.truncate(CAPACITY);
                }
            }
            Err(mpsc::TryRecvError::Empty) => return repaint,
            Err(mpsc::TryRecvError::Disconnected) => self.failed = true,
        }
        self.in_flight = false;
        if self.stale_probe {
            self.retry_media();
        }
        repaint || self.waiting
    }

    // A detached batch may still populate the cache. Only a viewport that
    // asked for scenes needs to poll it or repaint on its completion.
    pub fn pending(&self) -> bool {
        self.in_flight && self.waiting
    }

    pub fn clear_viewport(&mut self) {
        self.wanted.clear();
        self.requested = 0;
        self.waiting = false;
        self.active_fallback = false;
    }

    pub fn matches(&self, aspect: f32, revision: u64) -> bool {
        self.aspect == aspect && self.revision == revision
    }

    pub fn begin(&mut self, aspect: f32, revision: u64) {
        if !self.matches(aspect, revision) {
            self.revision = revision;
            self.aspect = aspect;
            self.cache.clear();
        }
        self.clear_viewport();
    }

    pub fn get(&mut self, key: &Key) -> Option<Arc<Scene>> {
        // Never let a dense system grid evict its own visible cards in a
        // perpetual reload loop. Beyond this budget render the item labels.
        self.requested += 1;
        if self.requested > CAPACITY {
            return None;
        }
        if let Some(index) = self.cache.iter().position(|(k, _)| k == key) {
            let entry = self.cache.remove(index).unwrap();
            let scene = entry.1.clone();
            self.cache.push_front(entry);
            scene
        } else {
            // Even an unrelated batch must drain before a miss can run.
            self.waiting = true;
            if !self.in_flight
                && !self.failed
                && self.wanted.len() < CAPACITY
                && !self.wanted.contains(key)
            {
                self.wanted.push(key.clone());
            }
            None
        }
    }

    pub fn submit(&mut self, page: &Page<'_>, active: &Key, scene: Option<&Scene>) {
        self.active_fallback = !page.systems() && scene.is_some_and(|s| s.media_fallback);
        let needs_counts = scene.is_some_and(|s| s.needs_counts);
        if self.failed || self.in_flight {
            self.waiting |= needs_counts && matches!(page, Page::Library(..));
            return;
        }
        // Never crawl neighbouring systems just to draw their carousel tiles.
        let survey = if needs_counts || (!page.systems() && scene.is_none() && self.probe_media) {
            page.survey()
                .map(|request| (active.clone(), request, needs_counts))
        } else {
            None
        };
        if needs_counts && survey.is_some() && self.wanted.len() < CAPACITY {
            self.wanted.push(active.clone());
        }
        if !self.wanted.is_empty() {
            self.waiting = true;
            self.in_flight = self
                .requests
                .try_send(Batch {
                    aspect: self.aspect,
                    keys: std::mem::take(&mut self.wanted),
                    survey,
                    revision: self.revision,
                })
                .is_ok();
            self.failed = !self.in_flight;
        }
    }
}

#[test]
fn counts_pass_preserves_the_first_media_survey() {
    use std::fs;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    fs::write(
        base.join("capabilities.xml"),
        r#"<themeCapabilities>
        <variant name="art"><override><trigger>noMedia</trigger><mediaType>cover</mediaType>
        <useVariant>plain</useVariant></override></variant><variant name="plain"/>
        </themeCapabilities>"#,
    )
    .unwrap();
    fs::write(
        base.join("theme.xml"),
        r#"<theme>
        <variant name="art"><view name="gamelist"><textlist name="games"/></view></variant>
        <variant name="plain"><view name="gamelist"><textlist name="games"/>
        <gamelistinfo name="info"/></view></variant></theme>"#,
    )
    .unwrap();
    let root = base.join("roms");
    fs::create_dir_all(root.join("gb")).unwrap();
    fs::write(root.join("gb/A.gb"), []).unwrap();
    let mut browser =
        retroflux_browser::Browser::new(root, base.into(), &["gb"], Default::default());
    let limit = Instant::now() + Duration::from_secs(5);
    let wait = |browser: &mut retroflux_browser::Browser| {
        while !browser.update() {
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
    };
    wait(&mut browser);
    browser.open(0, false);
    wait(&mut browser);
    let page = Page::library(&browser).unwrap();
    let key = page.key(0);
    let mut scenes = Scenes::new(
        Theme::open(base).unwrap(),
        Settings::default(),
        Default::default(),
    )
    .unwrap();
    let mut load = || {
        scenes.begin(1., 0);
        let scene = scenes.get(&key);
        scenes.submit(&page, &key, scene.as_deref());
        while !scenes.update() {
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
        scenes.get(&key).unwrap()
    };
    assert!(load().needs_counts);
    // Changing the probe result without refreshing exposes a second media walk.
    let art = base.join("ES-DE/downloaded_media/gb/covers");
    fs::create_dir_all(&art).unwrap();
    fs::write(art.join("A.png"), []).unwrap();
    let scene = load();
    assert_eq!(scene.counts.unwrap().games, 1);
    assert!(scene.layers.iter().any(|e| e.kind == "gamelistinfo"));
}
