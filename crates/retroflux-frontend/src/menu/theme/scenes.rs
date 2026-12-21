//! The compiler and its source cache live on one worker. A miss requests the
//! current viewport, never a job per library entry. At most one batch is in
//! flight, so scrolling cannot build a backlog of stale filesystem reads.
use std::collections::VecDeque;
use std::sync::{Arc, mpsc};

use retroflux_library::System;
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

pub(super) struct Scene {
    pub layers: Vec<Element>,
    pub primary: usize,
    pub transitions: retroflux_theme::Profile,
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
    let compiled = theme.compile(&key.theme, &key.name, &settings, aspect)?;
    let transitions = compiled.transitions.clone();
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
            layers,
            primary,
            transitions,
        }))
}

struct Batch {
    aspect: f32,
    keys: Vec<Key>,
    media: Option<Vec<Arc<System>>>,
}

type Cached = (Key, Option<Arc<Scene>>);
// Keep enough distinct system cards to cover a 30-item carousel plus its guards.
const CAPACITY: usize = 40;

pub(super) struct Scenes {
    cache: VecDeque<Cached>,
    wanted: Vec<Key>,
    requested: usize,
    aspect: f32,
    probe_media: bool,
    requests: mpsc::SyncSender<Batch>,
    replies: mpsc::Receiver<(f32, Vec<Cached>)>,
    pub pending: bool,
    failed: bool,
}

impl Scenes {
    pub fn new(mut theme: Theme, settings: Settings) -> std::io::Result<Self> {
        let probe_media = settings.available_media.is_none()
            && theme
                .capabilities()
                .variants
                .iter()
                .any(|v| v.no_media.is_some() || v.no_videos.is_some());
        let (requests, rx) = mpsc::sync_channel::<Batch>(1);
        let (tx, replies) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("retroflux-theme".into())
            .spawn(move || {
                while let Ok(Batch {
                    aspect,
                    keys,
                    media,
                }) = rx.recv()
                {
                    let mut settings = settings.clone();
                    if let Some(media) = media {
                        let mut available = Vec::new();
                        for system in media {
                            for kind in system.available_media() {
                                if !available.contains(&kind) {
                                    available.push(kind);
                                }
                            }
                        }
                        settings.available_media = Some(available);
                    }
                    let batch = keys
                        .into_iter()
                        .map(|key| {
                            let scene = match compile(&mut theme, &key, &settings, aspect) {
                                Ok(scene) => scene.map(Arc::new),
                                Err(error) => {
                                    eprintln!("{}", diagnostic(&key.name, &error.to_string()));
                                    None
                                }
                            };
                            (key, scene)
                        })
                        .collect();
                    if tx.send((aspect, batch)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            cache: VecDeque::new(),
            wanted: Vec::new(),
            requested: 0,
            aspect: 0.,
            probe_media,
            requests,
            replies,
            pending: false,
            failed: false,
        })
    }

    pub fn update(&mut self) -> bool {
        if !self.pending {
            return false;
        }
        match self.replies.try_recv() {
            Ok((aspect, scenes)) => {
                if aspect == self.aspect {
                    for entry in scenes {
                        self.cache.push_front(entry);
                    }
                    self.cache.truncate(CAPACITY);
                }
            }
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => self.failed = true,
        }
        self.pending = false;
        true
    }

    pub fn begin(&mut self, aspect: f32) {
        if self.aspect != aspect {
            self.aspect = aspect;
            self.cache.clear();
        }
        self.wanted.clear();
        self.requested = 0;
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
            if !self.pending
                && !self.failed
                && self.wanted.len() < CAPACITY
                && !self.wanted.contains(key)
            {
                self.wanted.push(key.clone());
            }
            None
        }
    }

    pub fn submit(&mut self, page: &Page<'_>) {
        if !self.wanted.is_empty() {
            self.pending = self
                .requests
                .try_send(Batch {
                    aspect: self.aspect,
                    keys: std::mem::take(&mut self.wanted),
                    media: (self.probe_media && !page.systems()).then(|| page.media_systems()),
                })
                .is_ok();
            self.failed = !self.pending;
        }
    }
}
