use retroflux_library::Media;
pub use retroflux_metadata::raster;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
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

// Like RetroArch 69a4f0e gfx/gfx_thumbnail.c, a pending request is not a
// missing thumbnail. Local reads start immediately, independent of DB lookups.
struct Slot {
    path: PathBuf,
    media: Arc<Media>,
    image: Poll<Option<Image>>,
}

#[derive(Default)]
pub(super) struct Artwork {
    // Only live slots can dispatch work. The recent list holds hits only,
    // most recently selected first, never a pending request or a miss.
    slots: Vec<Slot>,
    recent: Vec<Slot>,
    active: Option<Arc<Media>>,
    worker: Option<Worker>,
    wake: super::Wake,
}

impl Artwork {
    pub fn new(wake: super::Wake) -> Self {
        Self {
            wake,
            ..Self::default()
        }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.recent.clear();
    }

    // A jump outside the indexed window can temporarily have no row at all.
    // Stop displaying and scheduling, but keep reusable pixels across the fill.
    pub fn unselect(&mut self) {
        let old = std::mem::take(&mut self.slots);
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

    pub fn select(&mut self, game: &Game, neighbours: [Option<&Game>; 2]) {
        let Some(selected) = game.media("image") else {
            self.clear();
            return;
        };
        if self
            .slots
            .first()
            .is_some_and(|slot| *slot.media == selected && slot.path == game.path)
        {
            return;
        }

        // Pick up a completed prefetch even if input beat the next poll.
        self.receive();
        let mut old = std::mem::take(&mut self.slots);
        // On an adjacent move, spend the next decode ahead of the cursor.
        // The previous row can be reused from recent if we turn around.
        let mut neighbours = neighbours;
        if neighbours.iter().all(Option::is_some)
            && let Some(previous) = old.first()
            && let Some(behind) = neighbours
                .iter_mut()
                .find(|n| n.is_some_and(|g| g.path == previous.path))
        {
            *behind = None;
        }
        let nearby = neighbours
            .into_iter()
            .flatten()
            .filter_map(|g| Some((&g.path, g.media("image")?)));
        for (path, media) in std::iter::once((&game.path, selected)).chain(nearby) {
            if self.slots.iter().any(|s| *s.media == media) {
                continue;
            }
            let take = |slots: &mut Vec<Slot>| {
                slots
                    .iter()
                    .position(|s| *s.media == media && s.path == *path)
                    .map(|i| slots.remove(i))
            };
            let slot = take(&mut old)
                .or_else(|| take(&mut self.recent))
                .unwrap_or_else(|| Slot {
                    path: path.clone(),
                    media: Arc::new(media),
                    image: Poll::Pending,
                });
            self.slots.push(slot);
        }
        self.remember(old);
        self.dispatch();
    }

    pub fn invalidate(&mut self, path: &Path) {
        self.recent.retain(|s| s.path != path);
        for slot in self.slots.iter_mut().filter(|s| s.path == path) {
            // A pre-publication miss may still be in flight.
            slot.media = Arc::new((*slot.media).clone());
            slot.image = Poll::Pending;
        }
        self.dispatch();
    }

    pub fn pending(&self) -> bool {
        self.slots.iter().any(|s| s.image.is_pending())
    }

    pub fn selected_pending(&self) -> bool {
        self.slots.first().is_some_and(|s| s.image.is_pending())
    }

    pub fn image(&self) -> Option<Image> {
        match &self.slots.first()?.image {
            Poll::Ready(image) => image.clone(),
            Poll::Pending => None,
        }
    }

    pub fn update(&mut self) -> bool {
        let pending = self.selected_pending();
        self.receive();
        self.dispatch();
        pending && !self.selected_pending()
    }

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
            .find(|s| Arc::ptr_eq(&s.media, active))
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
            .is_some_and(|w| w.requests.try_send(slot.media.clone()).is_ok())
        {
            self.active = Some(slot.media.clone());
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
    requests: mpsc::SyncSender<Arc<Media>>,
    results: mpsc::Receiver<Option<Image>>,
}

impl Worker {
    fn start(wake: super::Wake) -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Arc<Media>>(1);
        let (tx, results) = mpsc::sync_channel(1);
        // Dropping the channels lets the worker exit without joining on I/O.
        thread::Builder::new()
            .name("retroflux-artwork".into())
            .spawn(move || {
                while let Ok(media) = rx.recv() {
                    let image = media.find_map(|path| {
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
            let (requests, rx) = mpsc::sync_channel(1);
            let (tx, results) = mpsc::sync_channel(1);
            let mut art = Artwork {
                worker: Some(Worker { requests, results }),
                ..Default::default()
            };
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
    fn reversing_while_loading_prefetches_ahead_not_the_abandoned_row() {
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, results) = mpsc::sync_channel(1);
        let mut art = Artwork {
            worker: Some(Worker { requests, results }),
            ..Default::default()
        };
        let root = tempfile::tempdir().unwrap();
        let [a, b, c, d] = ["a.gb", "b.gb", "c.gb", "d.gb"].map(|name| game(root.path(), name));
        art.select(&d, [None, Some(&c)]);
        rx.try_recv().unwrap();
        art.select(&c, [Some(&d), Some(&b)]);
        art.select(&b, [Some(&c), Some(&a)]);
        tx.send(None).unwrap();
        art.update();
        assert_eq!(*rx.try_recv().unwrap(), b.media("image").unwrap());
        tx.send(None).unwrap();
        art.update();
        assert_eq!(*rx.try_recv().unwrap(), a.media("image").unwrap());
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
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, results) = mpsc::sync_channel(1);
        let mut art = Artwork {
            worker: Some(Worker { requests, results }),
            ..Artwork::default()
        };
        let root = tempfile::tempdir().unwrap();
        let a = game(root.path(), "a.gb");
        let b = game(root.path(), "b.gb");
        let c = game(root.path(), "c.gb");
        art.select(&a, [Some(&b), None]);
        assert_eq!(*rx.try_recv().unwrap(), a.media("image").unwrap());
        art.clear();
        assert!(!art.pending(), "don't poll hidden previews");
        art.select(&b, [None, None]);
        art.select(&c, [Some(&b), None]);
        assert!(rx.try_recv().is_err());
        tx.send(Some((1, 1, Arc::from([0; 4])))).unwrap();
        assert!(!art.update());
        assert!(art.image().is_none() && art.selected_pending());
        assert_eq!(*rx.try_recv().unwrap(), c.media("image").unwrap());
        tx.send(None).unwrap();
        assert!(art.update(), "show the fallback only now");
        assert!(!art.selected_pending());
        assert_eq!(*rx.try_recv().unwrap(), b.media("image").unwrap());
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
