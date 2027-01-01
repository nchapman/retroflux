//! A bounded, demand-driven media player. A lane owns at most one displayed
//! picture and one future picture. Decoders never run on the display thread.
//! The host wakes at the next presentation time, not at the decoder's speed.
mod animation;
mod stream;
mod video;

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use retroflux_library::Media;
use retroflux_theme::Element;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};

use super::Wake;
use super::assets::Raster;
use super::data::Page;
use crate::cadence::Cadence;
use stream::{Frame, Session, Worker};

#[derive(Clone)]
struct Picture {
    width: u32,
    height: u32,
    pixels: Arc<[u8]>,
}

#[derive(PartialEq)]
enum Source {
    Animation {
        path: PathBuf,
        speed: f32,
        direction: String,
    },
    Video {
        file: Option<PathBuf>,
        game: Option<Media>,
        fallback: Option<PathBuf>,
    },
}

#[derive(PartialEq)]
struct Spec {
    source: Source,
    raster: Raster,
    iterations: u32,
}

// Independent lanes keep an expensive H.264 frame from freezing the interface
// animation. Fixed limits bound both worker stacks and the working set.
#[derive(Default)]
pub(super) struct Playback {
    wake: Wake,
    video: Lane,
    animations: [Lane; 2],
    // Coalesce independent decoder clocks into at most one presentation per
    // display interval. Input, newly loaded assets and first frames bypass it.
    cadence: Cadence,
    not_before: Option<Instant>,
    pub fade_end: Option<Instant>,
    videos: bool,
    pub animated: bool,
}

struct Lane {
    worker: Option<Worker>,
    track: Option<Track>,
    visible: Option<Preview>,
    demand: SharedSubjectMutRef<'static, Lane, Infallible>,
}

struct Preview {
    spec: Arc<Spec>,
    delay: Duration,
    now: Instant,
}

impl Default for Lane {
    fn default() -> Self {
        // Each lane owns its subscription. Time belongs to the first binding,
        // not its identity: unrelated redraws must not postpone a preview.
        let demand: SharedSubjectMutRef<'static, Lane, Infallible> = Shared::subject_mut_ref();
        demand
            .clone()
            .distinct_until_key_changed(|lane| {
                lane.visible.as_ref().map(|p| (p.spec.clone(), p.delay))
            })
            .subscribe(|lane| {
                // Replacing the track drops both channels of the old session.
                lane.track = lane
                    .visible
                    .as_ref()
                    .map(|p| Track::new(p.spec.clone(), p.now + p.delay));
            });
        Self {
            worker: None,
            track: None,
            visible: None,
            demand,
        }
    }
}

impl Lane {
    fn bind(&mut self, preview: Option<Preview>) {
        self.visible = preview;
        self.demand.clone().next(self);
    }
}

struct Track {
    spec: Arc<Spec>,
    session: Option<Session>,
    start: Option<Instant>,
    due: Option<Instant>,
    elapsed: Duration,
    retry: Duration,
    picture: Option<Picture>,
    ended: bool,
}

pub(super) enum Display {
    Still,
    Blank,
    Moving(super::assets::Bitmap, f32),
}

impl Playback {
    pub fn new(wake: Wake) -> Self {
        Self {
            wake,
            ..Default::default()
        }
    }

    pub fn begin(&mut self, cadence: Cadence, videos: bool, animated: bool) {
        self.cadence = cadence;
        self.videos = videos;
        self.animated = animated;
        self.fade_end = None;
    }

    fn lanes(&mut self) -> impl Iterator<Item = &mut Lane> {
        std::iter::once(&mut self.video).chain(&mut self.animations)
    }

    pub fn finish(&mut self) {
        let wake = self.wake.clone();
        for lane in self.lanes() {
            // Only an accepted frame can start a decoder. A retained frame
            // during scene compilation carries pixels but no live bindings.
            let Some(preview) = lane.visible.take() else {
                lane.bind(None);
                continue;
            };
            if let Some(track) = &mut lane.track
                && track.session.is_none()
                && track.due.is_some_and(|due| preview.now >= due)
            {
                track.open(&mut lane.worker, preview.now, &wake);
            }
        }
    }

    pub fn stop(&mut self) {
        self.not_before = None;
        self.fade_end = None;
        for lane in self.lanes() {
            lane.bind(None);
        }
    }

    // First-frame work is asynchronous like asset discovery. Once started,
    // steady playback uses only absolute deadlines (no loading indicator).
    pub fn pending(&self) -> bool {
        std::iter::once(&self.video)
            .chain(&self.animations)
            .any(|lane| lane.track.as_ref().is_some_and(Track::awaiting_first))
    }

    pub fn presented(&mut self, next_frame: Instant) {
        self.not_before = Some(next_frame);
    }

    pub fn deadline(&self) -> Option<Instant> {
        std::iter::once(&self.video)
            .chain(&self.animations)
            .filter_map(|lane| lane.track.as_ref())
            .filter(|track| !track.awaiting_first() || !self.wake.connected())
            .filter_map(|track| track.wake(self.not_before))
            .min()
    }

    pub fn update(&mut self, now: Instant) -> bool {
        let mut changed = false;
        let not_before = self.not_before;
        let cadence = self.cadence;
        let wake = self.wake.clone();
        for lane in self.lanes() {
            if let Some(track) = &mut lane.track
                && (track.wake(not_before).is_some_and(|due| now >= due)
                    || track.awaiting_first() && wake.connected())
            {
                changed |= track.advance(&mut lane.worker, now, cadence, &wake);
            }
        }
        changed
    }

    pub fn display(
        &mut self,
        e: &Element,
        page: &Page<'_>,
        index: usize,
        raster: Raster,
        now: Instant,
    ) -> Display {
        let (lane, source, delay) = if e.kind == "animation" {
            if !self.animated {
                return Display::Blank;
            }
            let Some(path) = e.path("path") else {
                return Display::Blank;
            };
            let Some(lane) = self
                .animations
                .iter_mut()
                .find(|lane| lane.visible.is_none())
            else {
                return Display::Blank;
            };
            (
                lane,
                Source::Animation {
                    path: path.to_owned(),
                    speed: e.float("speed").unwrap_or(1.).clamp(0.1, 10.),
                    direction: e.string("direction").unwrap_or("normal").to_owned(),
                },
                Duration::ZERO,
            )
        } else {
            if self.video.visible.is_some() || !self.videos {
                return Display::Still;
            }
            let file = e.path("path").map(PathBuf::from);
            let game = if file.is_none() {
                page.media(index, "video").map(|key| key.into_owned())
            } else {
                None
            };
            let fallback = e.path("default").map(PathBuf::from);
            if file.is_none() && game.is_none() && fallback.is_none() {
                return Display::Still;
            }
            let delay = if e.string("imageType").is_some() {
                Duration::from_secs_f32(e.float("delay").unwrap_or(1.5).clamp(0., 15.))
            } else {
                Duration::ZERO
            };
            (
                &mut self.video,
                Source::Video {
                    file,
                    game,
                    fallback,
                },
                delay,
            )
        };
        let spec = Spec {
            source,
            raster,
            iterations: e.uint("iterationCount").unwrap_or(0).min(10),
        };
        lane.bind(Some(Preview {
            spec: Arc::new(spec),
            delay,
            now,
        }));
        let track = lane.track.as_ref().unwrap();
        let Some(picture) = &track.picture else {
            return if track.ended && e.string("onIterationsDone") != Some("image") {
                Display::Blank
            } else {
                Display::Still
            };
        };
        let mut opacity = 1.;
        if e.kind == "video" {
            let duration = e.float("fadeInTime").unwrap_or(1.).clamp(0., 8.);
            let start = track.start.unwrap();
            let end = start + Duration::from_secs_f32(duration);
            if now < end {
                opacity = now.saturating_duration_since(start).as_secs_f32() / duration;
                self.fade_end = Some(end);
            }
        }
        Display::Moving(
            super::assets::Bitmap {
                width: picture.width,
                height: picture.height,
                pixels: picture.pixels.clone(),
                aspect: picture.width as f32 / picture.height as f32,
            },
            opacity,
        )
    }
}

impl Track {
    const INITIAL_RETRY: Duration = Duration::from_millis(4);

    // Back off only missed polls, never a decoder's presentation timestamps.
    fn defer(&mut self, now: Instant) {
        self.due = Some(now + self.retry);
        self.retry = (self.retry * 2).min(Duration::from_millis(32));
    }

    fn awaiting_first(&self) -> bool {
        self.start.is_none() && self.session.is_some()
    }

    fn wake(&self, not_before: Option<Instant>) -> Option<Instant> {
        let due = self.due?;
        Some(if self.start.is_some() {
            due.max(not_before.unwrap_or(due))
        } else {
            due
        })
    }

    fn new(spec: Arc<Spec>, due: Instant) -> Self {
        Self {
            spec,
            due: Some(due),
            start: None,
            elapsed: Duration::ZERO,
            retry: Self::INITIAL_RETRY,
            picture: None,
            session: None,
            ended: false,
        }
    }

    fn open(&mut self, worker: &mut Option<Worker>, now: Instant, wake: &Wake) {
        if worker.is_none() {
            *worker = Worker::start(wake.clone());
        }
        let Some(owner) = worker else {
            self.due = None;
            return;
        };
        match owner.open(self.spec.clone()) {
            Ok(session) => {
                self.session = Some(session);
                self.retry = Self::INITIAL_RETRY;
            }
            Err(mpsc::TrySendError::Full(_)) => self.defer(now),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                *worker = None;
                self.due = None;
            }
        }
    }

    fn advance(
        &mut self,
        worker: &mut Option<Worker>,
        now: Instant,
        cadence: Cadence,
        wake: &Wake,
    ) -> bool {
        if self.session.is_none() {
            self.open(worker, now, wake);
        }
        let Some(session) = &self.session else {
            return self.due.is_none();
        };
        let frame = match session.frames.try_recv() {
            Ok(frame) => frame,
            Err(mpsc::TryRecvError::Empty) => {
                self.defer(now);
                return false;
            }
            Err(mpsc::TryRecvError::Disconnected) => Frame::Failed,
        };
        self.retry = Self::INITIAL_RETRY;
        self.due = None;
        match frame {
            Frame::Picture(picture, next) => {
                self.picture = Some(picture);
                let start = *self.start.get_or_insert(now);
                if let Some(next) = next {
                    // Recover after stalls without decoding a backlog. Animations
                    // sample the clock directly; video continues in decode order.
                    // Keep slower source timestamps even after a late draw.
                    let next = if next <= now.saturating_duration_since(start)
                        || next < self.elapsed + cadence.interval()
                    {
                        next.max(cadence.next(start, now) - start)
                    } else {
                        next
                    };
                    if session.request.try_send(next).is_ok() {
                        self.elapsed = next;
                        self.due = start.checked_add(next);
                    }
                }
            }
            Frame::End | Frame::Failed => {
                self.ended = matches!(frame, Frame::End);
                self.picture = None;
            }
        }
        if self.due.is_none() {
            self.session = None;
        }
        true
    }
}

#[cfg(test)]
pub(super) use video::tests::red as preview;
#[cfg(test)]
mod tests;
