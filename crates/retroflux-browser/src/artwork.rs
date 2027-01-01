use retroflux_library::Media;
pub use retroflux_metadata::raster;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubject};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::task::Poll;
use std::thread;

use super::Game;

const MAX_SIDE: u32 = 2048;
// In addition to the three live slots (3 MiB worst case). Bound tiny
// thumbnails by count too, so lookup and invalidation stay cheap.
const RECENT_BYTES: usize = 4 * 1024 * 1024;
const RECENT_LIMIT: usize = 16;

/// Cover width, height (at most 512 each), and tightly packed RGBA8 pixels.
pub type Image = (u32, u32, Arc<[u8]>);

// Like RetroArch 4e43908 gfx/gfx_thumbnail.c, distinguish pending from
// missing and retire obsolete demand without waiting for a decode to finish.
#[derive(Clone, PartialEq)]
struct Cover {
    path: PathBuf,
    media: Media,
}

impl Cover {
    fn for_game(game: &Game) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            media: game.media("image")?,
            path: game.path.clone(),
        }))
    }
}

#[derive(Clone, PartialEq)]
struct Selection {
    selected: Arc<Cover>,
    neighbours: [Option<Arc<Cover>>; 2],
}

#[derive(Clone)]
enum Input {
    Select(Selection),
    Park(Arc<Cover>),
    Gap,
    Hidden,
    Invalidate(PathBuf),
}

enum Demand {
    Replace(Vec<Arc<Cover>>),
    Clear,
    Park(Arc<Cover>),
    Refresh { path: PathBuf, requested: bool },
}

// Only real movement changes the look-ahead direction. A row fill can
// replace the neighbours without moving focus, and downloads never move it.
#[derive(Default)]
struct Focus {
    current: Option<Selection>,
    behind: Option<Arc<Cover>>,
}

impl Focus {
    fn demand(&mut self, input: Input) -> Option<Demand> {
        let selection = match input {
            Input::Invalidate(path) => {
                return Some(Demand::Refresh {
                    path,
                    requested: self.current.is_some(),
                });
            }
            Input::Park(cover) => {
                *self = Self::default();
                return Some(Demand::Park(cover));
            }
            Input::Gap | Input::Hidden => {
                *self = Self::default();
                // An indexed window gap keeps decoded pixels; hiding releases them.
                return Some(if matches!(input, Input::Gap) {
                    Demand::Replace(Vec::new())
                } else {
                    Demand::Clear
                });
            }
            Input::Select(selection) => selection,
        };
        if self.current.as_ref() == Some(&selection) {
            return None;
        }
        if let Some(old) = self.current.replace(selection.clone())
            && old.selected != selection.selected
        {
            self.behind = Some(old.selected);
        }
        let mut wanted = Vec::with_capacity(3);
        wanted.push(selection.selected);
        // In a two-game list both offsets wrap to the same neighbour.
        let two_choices = matches!(&selection.neighbours, [Some(a), Some(b)] if a != b);
        for cover in selection.neighbours.into_iter().flatten() {
            if two_choices && Some(&cover) == self.behind.as_ref() {
                continue;
            }
            if !wanted.iter().any(|c| c.media == cover.media) {
                wanted.push(cover);
            }
        }
        Some(Demand::Replace(wanted))
    }
}

pub(super) struct Artwork {
    input: SharedSubject<'static, Input, Infallible>,
    loader: Arc<Mutex<Loader>>,
}

impl Default for Artwork {
    fn default() -> Self {
        Self::new(super::Wake::default())
    }
}

impl Artwork {
    pub fn new(wake: super::Wake) -> Self {
        let input = Shared::subject();
        let loader = Arc::new(Mutex::new(Loader {
            wake,
            ..Loader::default()
        }));
        let sink = loader.clone();
        // The subject owns the synchronous subscription. Only the browser
        // accesses the sink; the worker returns pixels through its channel,
        // never by locking this state or emitting back into the subject.
        input
            .clone()
            .scan_map(Focus::default(), Focus::demand)
            .filter_map(std::convert::identity)
            .subscribe(move |demand| sink.lock().unwrap().apply(demand));
        Self { input, loader }
    }

    pub fn clear(&mut self) {
        self.input.next(Input::Hidden);
    }

    pub fn park(&mut self, game: &Game) {
        self.input
            .next(Cover::for_game(game).map_or(Input::Hidden, Input::Park));
    }

    pub fn unselect(&mut self) {
        self.input.next(Input::Gap);
    }

    pub fn select(&mut self, game: &Game, neighbours: [Option<&Game>; 2]) {
        let Some(selected) = Cover::for_game(game) else {
            self.clear();
            return;
        };
        self.input.next(Input::Select(Selection {
            selected,
            neighbours: neighbours.map(|g| g.and_then(Cover::for_game)),
        }));
    }

    pub fn invalidate(&mut self, path: &Path) {
        self.input.next(Input::Invalidate(path.to_owned()));
    }

    fn loader(&self) -> std::sync::MutexGuard<'_, Loader> {
        self.loader.lock().unwrap()
    }

    pub fn pending(&self) -> bool {
        self.loader().slots.iter().any(|s| s.image.is_pending())
    }

    pub fn selected_pending(&self) -> bool {
        self.loader().selected_pending()
    }

    pub fn image(&self) -> Option<Image> {
        match &self.loader().slots.first()?.image {
            Poll::Ready(image) => image.clone(),
            Poll::Pending => None,
        }
    }

    pub fn update(&mut self) -> bool {
        let mut loader = self.loader();
        let pending = loader.selected_pending();
        loader.receive();
        loader.dispatch();
        pending && !loader.selected_pending()
    }
}

struct Slot {
    cover: Arc<Cover>,
    image: Poll<Option<Image>>,
}

#[derive(Default)]
struct Loader {
    slots: Vec<Slot>,
    recent: Vec<Slot>,
    active: Option<Arc<Cover>>,
    worker: Option<Worker>,
    wake: super::Wake,
}

impl Loader {
    fn selected_pending(&self) -> bool {
        self.slots.first().is_some_and(|s| s.image.is_pending())
    }

    fn apply(&mut self, demand: Demand) {
        match demand {
            Demand::Clear => {
                self.slots.clear();
                self.recent.clear();
            }
            Demand::Park(cover) => {
                // Like RetroArch 4e43908 ozone_thumbnails_reload, keep CPU pixels
                // across a content switch. Reuse only an already decoded match;
                // neither the transition nor gameplay should start new work.
                self.replace(vec![cover]);
                self.slots
                    .retain(|s| matches!(s.image, Poll::Ready(Some(_))));
                self.recent.clear();
            }
            Demand::Refresh { path, requested } => {
                self.recent.retain(|s| s.cover.path != path);
                if !requested {
                    self.slots.retain(|s| s.cover.path != path);
                    return;
                }
                for slot in self.slots.iter_mut().filter(|s| s.cover.path == path) {
                    // A pre-publication miss may still be in flight.
                    slot.cover = Arc::new((*slot.cover).clone());
                    slot.image = Poll::Pending;
                }
            }
            Demand::Replace(wanted) => self.replace(wanted),
        }
        self.dispatch();
    }

    fn replace(&mut self, wanted: Vec<Arc<Cover>>) {
        // Pick up completed prefetches even if input beat the next poll.
        if !wanted.is_empty() {
            self.receive();
        }
        let mut old = std::mem::take(&mut self.slots);
        self.slots = wanted
            .into_iter()
            .map(|cover| {
                let take = |slots: &mut Vec<Slot>| {
                    slots
                        .iter()
                        .position(|s| s.cover == cover)
                        .map(|i| slots.remove(i))
                };
                take(&mut old)
                    .or_else(|| take(&mut self.recent))
                    .unwrap_or(Slot {
                        cover,
                        image: Poll::Pending,
                    })
            })
            .collect();
        self.remember(old);
    }

    fn remember(&mut self, old: Vec<Slot>) {
        if old.is_empty() {
            return;
        }
        self.recent.splice(..0, old);
        let mut bytes = 0;
        self.recent.retain(|slot| {
            let Poll::Ready(Some((_, _, pixels))) = &slot.image else {
                return false;
            };
            bytes += pixels.len();
            bytes <= RECENT_BYTES
        });
        self.recent.truncate(RECENT_LIMIT);
    }

    // Equality reuses a live slot, but a completion belongs to the exact
    // generation dispatched, not a later selection of the same ROM.
    fn receive(&mut self) {
        let Some(active) = &self.active else { return };
        let result = match self.worker.as_ref().unwrap().results.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                None
            }
        };
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|s| Arc::ptr_eq(&s.cover, active))
        {
            slot.image = Poll::Ready(result);
        }
        self.active = None;
    }

    fn dispatch(&mut self) {
        if self.active.is_some() {
            return;
        }
        let Some(slot) = self.slots.iter().find(|s| s.image.is_pending()) else {
            return;
        };
        if self.worker.is_none() {
            self.worker = Worker::start(self.wake.clone());
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.requests.try_send(slot.cover.clone()).is_ok())
        {
            self.active = Some(slot.cover.clone());
        } else {
            self.worker = None;
            for slot in &mut self.slots {
                if slot.image.is_pending() {
                    slot.image = Poll::Ready(None);
                }
            }
        }
    }
}

struct Worker {
    requests: mpsc::SyncSender<Arc<Cover>>,
    results: mpsc::Receiver<Option<Image>>,
}

impl Worker {
    fn start(wake: super::Wake) -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Arc<Cover>>(1);
        let (tx, results) = mpsc::sync_channel(1);
        // Dropping the channels lets the worker exit without joining on I/O.
        thread::Builder::new()
            .name("retroflux-artwork".into())
            .spawn(move || {
                while let Ok(cover) = rx.recv() {
                    let image = cover.media.find_map(|path| {
                        let image = decode(&raster::read(path)?)?;
                        #[cfg(feature = "artwork-bench")]
                        if let Some(report) = super::ARTWORK_DECODED.get() {
                            report(path);
                        }
                        Some(image)
                    });
                    if tx.send(image).is_err() {
                        break;
                    }
                    wake.post();
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}

fn decode(bytes: &[u8]) -> Option<Image> {
    let image = raster::decode(bytes, MAX_SIDE, |_, _| None)?;
    Some(thumbnail(image.width, image.height, image.pixels))
}

// Fit the renderer’s 512-pixel texture limit off the window thread.
fn thumbnail(width: u32, height: u32, pixels: Vec<u8>) -> Image {
    let longest = width.max(height);
    if longest <= 512 {
        return (width, height, pixels.into());
    }
    let w = (width * 512 / longest).max(1);
    let h = (height * 512 / longest).max(1);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = (y * height / h) * width;
        for x in 0..w {
            let offset = ((row + x * width / w) * 4) as usize;
            out.extend_from_slice(&pixels[offset..offset + 4]);
        }
    }
    (w, h, out.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn controlled() -> (
        Artwork,
        mpsc::Receiver<Arc<Cover>>,
        mpsc::SyncSender<Option<Image>>,
    ) {
        fn assert_send<T: Send>() {}
        assert_send::<Artwork>();
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, results) = mpsc::sync_channel(1);
        let art = Artwork::default();
        art.loader().worker = Some(Worker { requests, results });
        (art, rx, tx)
    }

    fn load(game: &Game) -> Option<Image> {
        game.media("image")?
            .find_map(|path| decode(&raster::read(path)?))
    }

    fn png(color: png::ColorType, width: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, 1);
        encoder.set_color(color);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(pixels)
            .unwrap();
        bytes
    }

    fn game(base: &Path, name: &str) -> Game {
        let system = retroflux_library::System::new(base.join("roms/gb"), base.join("ES-DE"));
        Game::new(system.root.join(name), Arc::new(system))
    }

    #[test]
    fn loads_media_by_stem_once_and_clears_on_deselection() {
        let root = tempfile::tempdir().unwrap();
        let game = game(root.path(), "A.b.gb");
        let dir = game.system.media.join("covers");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("A.b.png");
        fs::write(&path, png(png::ColorType::Rgb, 1, &[1, 2, 3])).unwrap();
        let mut art = Artwork::default();
        art.select(&game, [None, None]);
        assert!(art.pending());
        let timeout = Instant::now() + Duration::from_secs(5);
        while !art.update() {
            assert!(art.pending() && Instant::now() < timeout);
            thread::yield_now();
        }
        assert_eq!(art.image(), Some((1, 1, Arc::from([1, 2, 3, 255]))));
        fs::remove_file(path).unwrap();
        // Updating gamelist fields must not flash the placeholder or reread the file.
        let mut edited = game.clone();
        edited.name = "A new display name".into();
        art.select(&edited, [None, None]);
        assert!(!art.pending());
        assert!(!art.update());
        assert!(art.image().is_some());
        art.clear();
        assert!(art.image().is_none());
        assert!(!art.pending());
    }

    #[test]
    fn retains_recent_covers_across_jumps_but_invalidates_downloads_and_clears_on_hide() {
        let root = tempfile::tempdir().unwrap();
        let a = game(root.path(), "a.gb");
        let b = game(root.path(), "b.gb");
        let dir = a.system.media.join("covers");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.png"), png(png::ColorType::Rgb, 1, &[1, 2, 3])).unwrap();
        let mut art = Artwork::default();
        art.select(&a, [None, None]);
        let timeout = Instant::now() + Duration::from_secs(5);
        while !art.update() {
            assert!(Instant::now() < timeout);
            thread::yield_now();
        }
        let original = art.image().unwrap();
        art.select(&b, [None, None]);
        assert!(art.image().is_none());
        art.select(&a, [None, None]);
        assert!(Arc::ptr_eq(
            &art.image().expect("cached cover").2,
            &original.2
        ));
        art.select(&b, [None, None]);
        art.invalidate(&a.path);
        art.select(&a, [None, None]);
        assert!(art.selected_pending());
        while !art.update() {
            assert!(Instant::now() < timeout);
            thread::yield_now();
        }
        art.clear();
        art.select(&a, [None, None]);
        assert!(art.selected_pending());
    }

    #[test]
    fn recent_covers_evict_oldest_at_both_limits() {
        let root = tempfile::tempdir().unwrap();
        for side in [1, 512] {
            let (mut art, rx, tx) = controlled();
            let bytes = (side * side * 4) as usize;
            let limit = RECENT_LIMIT.min(RECENT_BYTES / bytes);
            let games: Vec<_> = (0..=limit)
                .map(|i| game(root.path(), &format!("{i}.gb")))
                .collect();
            for game in &games {
                art.select(game, [None, None]);
                rx.try_recv().unwrap();
                tx.send(Some((side, side, vec![0; bytes].into()))).unwrap();
                assert!(art.update());
            }
            art.unselect();
            assert!(art.image().is_none() && !art.pending());
            art.select(&games[1], [None, None]);
            assert!(art.image().is_some());
            art.select(&games[0], [None, None]);
            assert!(art.selected_pending());
        }
    }

    #[test]
    fn parked_cover_matches_the_launch_target_and_waits_for_visibility_after_invalidation() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let [a, b] = ["a.gb", "b.gb"].map(|name| game(root.path(), name));
        art.select(&a, [Some(&b), None]);
        assert_eq!(rx.try_recv().unwrap().path, a.path);
        tx.send(Some((1, 1, Arc::from([1; 4])))).unwrap();
        assert!(art.update());
        assert_eq!(rx.try_recv().unwrap().path, b.path);

        // A tap can launch a prefetched row without selecting it first.
        let cover = (1, 1, Arc::from([2; 4]));
        tx.send(Some(cover.clone())).unwrap();
        art.park(&b);
        assert_eq!(art.image(), Some(cover));
        assert!(!art.pending());
        art.invalidate(&b.path);
        assert!(art.image().is_none() && !art.pending());
        assert!(rx.try_recv().is_err());

        art.select(&b, [Some(&a), None]);
        assert_eq!(rx.try_recv().unwrap().path, b.path);
        art.park(&a);
        assert!(art.image().is_none() && !art.pending());
        tx.send(Some((1, 1, Arc::from([3; 4])))).unwrap();
        assert!(!art.update());
        assert!(art.image().is_none() && rx.try_recv().is_err());
    }

    #[test]
    fn wrapped_two_row_list_still_has_one_speculative_neighbour() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let [a, b] = ["a.gb", "b.gb"].map(|name| game(root.path(), name));
        art.select(&a, [Some(&b), Some(&b)]);
        assert_eq!(rx.try_recv().unwrap().path, a.path);
        art.select(&b, [Some(&a), Some(&a)]);
        tx.send(None).unwrap();
        assert!(!art.update());
        assert_eq!(rx.try_recv().unwrap().path, b.path);
        tx.send(None).unwrap();
        assert!(art.update());
        art.select(&a, [Some(&b), Some(&b)]);
        assert!(!art.pending(), "the first miss should still be live");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn rapid_reversal_and_repeated_publication_retire_previous_generations() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let [a, b, c, d] = ["a.gb", "b.gb", "c.gb", "d.gb"].map(|name| game(root.path(), name));
        art.select(&b, [Some(&c), Some(&a)]);
        assert_eq!(rx.try_recv().unwrap().path, b.path);
        art.select(&c, [Some(&d), Some(&b)]);
        art.select(&b, [Some(&c), Some(&a)]);
        assert!(rx.try_recv().is_err());
        let stale = (1, 1, Arc::from([1; 4]));
        tx.send(Some(stale.clone())).unwrap();
        assert!(!art.update());
        assert!(art.image().is_none());
        assert_eq!(rx.try_recv().unwrap().path, b.path);
        for result in [None, Some(stale)] {
            art.invalidate(&b.path);
            tx.send(result).unwrap();
            assert!(!art.update());
            assert!(art.image().is_none() && art.selected_pending());
            assert_eq!(rx.try_recv().unwrap().path, b.path);
        }
        let fresh = (1, 1, Arc::from([2; 4]));
        tx.send(Some(fresh.clone())).unwrap();
        assert!(art.update());
        assert_eq!(art.image(), Some(fresh));
        assert_eq!(rx.try_recv().unwrap().path, a.path);
        art.clear();
        tx.send(None).unwrap();
        assert!(!art.update());
        assert!(!art.pending() && art.image().is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn replaced_neighbours_displace_in_flight_work_without_retrying_a_selected_miss() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let [a, b, c] = ["a.gb", "b.gb", "c.gb"].map(|name| game(root.path(), name));
        art.select(&a, [Some(&b), None]);
        assert_eq!(rx.try_recv().unwrap().media, a.media("image").unwrap());
        tx.send(None).unwrap();
        assert!(art.update());
        assert_eq!(rx.try_recv().unwrap().media, b.media("image").unwrap());
        art.select(&a, [Some(&c), None]);
        assert!(!art.selected_pending());
        tx.send(Some((1, 1, Arc::from([1; 4])))).unwrap();
        assert!(!art.update());
        assert_eq!(rx.try_recv().unwrap().media, c.media("image").unwrap());
        art.select(&b, [None, None]);
        assert!(art.selected_pending());
    }

    #[test]
    fn reversing_while_loading_prefetches_ahead_not_the_abandoned_row() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let [a, b, c, d] = ["a.gb", "b.gb", "c.gb", "d.gb"].map(|name| game(root.path(), name));
        art.select(&d, [None, Some(&c)]);
        rx.try_recv().unwrap();
        art.select(&c, [Some(&d), Some(&b)]);
        art.select(&b, [Some(&c), Some(&a)]);
        tx.send(None).unwrap();
        art.update();
        assert_eq!(rx.try_recv().unwrap().media, b.media("image").unwrap());
        tx.send(None).unwrap();
        art.update();
        assert_eq!(rx.try_recv().unwrap().media, a.media("image").unwrap());
        tx.send(None).unwrap();
        art.update();
        assert!(!art.pending());
    }

    #[test]
    fn same_rom_in_a_different_media_tree_cannot_keep_the_old_image() {
        let root = tempfile::tempdir().unwrap();
        let mut game = game(root.path(), "A.gb");
        let dir = game.system.media.join("covers");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("A.png"), png(png::ColorType::Rgb, 1, &[1, 2, 3])).unwrap();
        let mut art = Artwork::default();
        art.select(&game, [None, None]);
        let timeout = Instant::now() + Duration::from_secs(5);
        while !art.update() {
            assert!(art.pending() && Instant::now() < timeout);
            thread::yield_now();
        }
        assert!(art.image().is_some());
        Arc::make_mut(&mut game.system).media = root.path().join("other/downloaded_media/gb");
        art.select(&game, [None, None]);
        assert!(art.image().is_none() && art.pending());
    }

    #[test]
    fn stock_art_prefers_miximages_and_falls_back_past_undecodable_media() {
        let root = tempfile::tempdir().unwrap();
        let game = game(root.path(), "Series/A.gb");
        for (kind, gray) in [
            ("covers", 1),
            ("titlescreens", 2),
            ("screenshots", 3),
            ("miximages", 4),
        ] {
            let dir = game.system.media.join(kind).join("Series");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("A.png"),
                png(png::ColorType::Grayscale, 1, &[gray]),
            )
            .unwrap();
        }
        assert_eq!(load(&game).unwrap().2[0], 4);
        fs::write(game.system.media.join("miximages/Series/A.png"), b"bad").unwrap();
        assert_eq!(load(&game).unwrap().2[0], 3);
    }

    #[test]
    fn stock_art_tries_other_extensions_before_the_next_kind() {
        let root = tempfile::tempdir().unwrap();
        let game = game(root.path(), "Series/A.gb");
        let dir = game.system.media.join("miximages/Series");
        fs::create_dir_all(&dir).unwrap();
        let cover = game.system.media.join("covers/Series");
        fs::create_dir_all(&cover).unwrap();
        fs::write(cover.join("A.png"), png(png::ColorType::Grayscale, 1, &[1])).unwrap();
        fs::write(dir.join("A.png"), b"broken").unwrap();
        fs::write(dir.join("A.jpg"), b"broken").unwrap();
        let mut bytes = Vec::new();
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&[10, 20, 30, 40], 1, 1, image_webp::ColorType::Rgba8)
            .unwrap();
        fs::write(dir.join("A.webp"), bytes).unwrap();
        assert_eq!(load(&game), Some((1, 1, Arc::from([10, 20, 30, 40]))));
    }

    #[test]
    fn starts_immediately_prioritizes_the_latest_selection_and_redraws_on_miss() {
        let (mut art, rx, tx) = controlled();
        let root = tempfile::tempdir().unwrap();
        let a = game(root.path(), "a.gb");
        let b = game(root.path(), "b.gb");
        let c = game(root.path(), "c.gb");
        art.select(&a, [Some(&b), None]);
        assert_eq!(rx.try_recv().unwrap().media, a.media("image").unwrap());
        art.clear();
        assert!(!art.pending(), "don't poll hidden previews");
        art.select(&b, [None, None]);
        art.select(&c, [Some(&b), None]);
        assert!(rx.try_recv().is_err());
        tx.send(Some((1, 1, Arc::from([0; 4])))).unwrap();
        assert!(!art.update());
        assert!(art.image().is_none() && art.selected_pending());
        assert_eq!(rx.try_recv().unwrap().media, c.media("image").unwrap());
        tx.send(None).unwrap();
        assert!(art.update(), "show the fallback only now");
        assert!(!art.selected_pending());
        assert_eq!(rx.try_recv().unwrap().media, b.media("image").unwrap());
        let image = (1, 1, Arc::from([1; 4]));
        tx.send(Some(image.clone())).unwrap();
        art.select(&b, [Some(&c), None]);
        assert_eq!(art.image(), Some(image));
        assert!(!art.pending());
    }

    #[test]
    fn scales_large_covers_to_the_renderer_limit() {
        let (w, h, pixels) = thumbnail(720, 960, vec![42; 720 * 960 * 4]);
        assert_eq!((w, h), (384, 512));
        assert_eq!(pixels.len(), 384 * 512 * 4);
        assert!(pixels.iter().all(|&v| v == 42));
    }

    #[test]
    fn preserves_alpha_and_rejects_truncated_or_oversized_pngs() {
        let bytes = png(png::ColorType::GrayscaleAlpha, 1, &[45, 67]);
        assert_eq!(decode(&bytes), Some((1, 1, Arc::from([45, 45, 45, 67]))));
        assert!(decode(&bytes[..bytes.len() - 12]).is_none());
        let wide = MAX_SIDE + 1;
        assert!(
            decode(&png(
                png::ColorType::Grayscale,
                wide,
                &vec![0; wide as usize]
            ))
            .is_none()
        );
    }

    #[test]
    fn missing_or_oversized_file_is_not_displayed() {
        let root = tempfile::tempdir().unwrap();
        let game = game(root.path(), "a.gb");
        let dir = game.system.media.join("covers");
        assert!(load(&game).is_none());
        assert!(!dir.exists());
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        fs::write(&path, png(png::ColorType::Grayscale, 1, &[7])).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(raster::MAX_FILE + 1)
            .unwrap();
        assert!(load(&game).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn ignores_symlinks_for_directory_and_file() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let game = game(root.path(), "a.gb");
        let path = root.path().join("a.png");
        fs::write(&path, png(png::ColorType::Rgb, 1, &[1, 2, 3])).unwrap();
        let dir = game.system.media.join("covers");
        fs::create_dir_all(&game.system.media).unwrap();
        symlink(root.path(), &dir).unwrap();
        assert!(load(&game).is_none());
        fs::remove_file(&dir).unwrap();
        fs::create_dir_all(&dir).unwrap();
        symlink(path, dir.join("a.png")).unwrap();
        assert!(load(&game).is_none());
    }
}
