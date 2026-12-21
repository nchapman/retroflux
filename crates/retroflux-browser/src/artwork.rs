use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::Game;

const DEBOUNCE: Duration = Duration::from_millis(100);
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SIDE: u32 = 2048;

/// Cover width, height (at most 512 each), and tightly packed RGBA8 pixels.
pub type Image = (u32, u32, Arc<[u8]>);

#[derive(Default)]
pub(super) struct Artwork {
    game: Option<Game>,
    due: Option<Instant>,
    worker: Option<Worker>,
    loading: bool,
    image: Option<Image>,
}

impl Artwork {
    pub fn select(&mut self, game: Option<&Game>) {
        if self.game.as_ref() == game {
            return;
        }
        self.image = None;
        self.game = game.cloned();
        self.due = game.map(|_| Instant::now() + DEBOUNCE);
    }

    pub fn pending(&self) -> bool {
        self.due.is_some() || self.loading
    }

    pub fn image(&self) -> Option<Image> {
        self.image.clone()
    }

    pub fn update(&mut self) -> bool {
        self.update_at(Instant::now())
    }

    fn update_at(&mut self, now: Instant) -> bool {
        if self.loading {
            let result = match self.worker.as_ref().unwrap().results.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    None
                }
            };
            self.loading = false;
            // Never queue behind a slow read. A new deadline supersedes it,
            // even if the cursor moved away and back to the same game.
            if self.due.is_none() && self.game.is_some() {
                self.image = result;
                return self.image.is_some();
            }
        }
        if self.due.is_some_and(|due| now >= due) {
            self.due = None;
            if self.worker.is_none() {
                self.worker = Worker::start();
            }
            if let (Some(worker), Some(game)) = (&self.worker, &self.game) {
                self.loading = worker.requests.try_send(game.clone()).is_ok();
            }
        }
        false
    }
}

struct Worker {
    requests: mpsc::SyncSender<Game>,
    results: mpsc::Receiver<Option<Image>>,
}

impl Worker {
    fn start() -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Game>(1);
        let (tx, results) = mpsc::sync_channel(1);
        // Dropping the channels lets the worker exit without joining on I/O.
        thread::Builder::new()
            .name("retroflux-artwork".into())
            .spawn(move || {
                while let Ok(game) = rx.recv() {
                    if tx.send(load(&game)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}

fn load(game: &Game) -> Option<Image> {
    // ES-DE 0b2897d, FileData::getImagePath. Try the next kind if the
    // available file isn't a PNG the stock renderer can safely decode.
    ["miximage", "screenshot", "titlescreen", "cover"]
        .into_iter()
        .find_map(|kind| load_image(&game.media_path(kind)?))
}

fn load_image(path: &Path) -> Option<Image> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Option<Image> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 16 * 1024 * 1024,
    });
    decoder.ignore_checksums(false);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let (width, height) = decoder.read_header_info().ok()?.size();
    if width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
            .collect(),
        _ => return None,
    };
    Some(thumbnail(width, height, rgba))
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
        art.select(Some(&game));
        assert!(art.pending());
        art.due = Some(Instant::now());
        let timeout = Instant::now() + Duration::from_secs(5);
        while !art.update() {
            assert!(art.pending() && Instant::now() < timeout);
            thread::yield_now();
        }
        assert_eq!(art.image(), Some((1, 1, Arc::from([1, 2, 3, 255]))));
        fs::remove_file(path).unwrap();
        art.select(Some(&game));
        assert!(!art.pending());
        assert!(!art.update());
        assert!(art.image().is_some());
        art.select(None);
        assert!(art.image().is_none());
        assert!(!art.pending());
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
    fn only_latest_settled_game_loads_and_stale_results_never_draw() {
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, results) = mpsc::sync_channel(1);
        let mut art = Artwork {
            worker: Some(Worker { requests, results }),
            ..Artwork::default()
        };
        let root = tempfile::tempdir().unwrap();
        let a = game(root.path(), "a.gb");
        let b = game(root.path(), "b.gb");
        art.select(Some(&a));
        let due = art.due.unwrap();
        art.select(Some(&a));
        assert_eq!(art.due, Some(due));
        assert!(!art.update_at(due - Duration::from_millis(1)));
        assert!(rx.try_recv().is_err());
        art.select(Some(&b));
        assert!(!art.update_at(art.due.unwrap()));
        assert_eq!(rx.try_recv().unwrap(), b);
        art.select(Some(&a));
        assert!(!art.update_at(art.due.unwrap()));
        assert!(rx.try_recv().is_err());
        tx.send(Some((1, 1, Arc::from([0; 4])))).unwrap();
        assert!(!art.update_at(art.due.unwrap()));
        assert!(art.image().is_none());
        assert_eq!(rx.try_recv().unwrap(), a);
        tx.send(None).unwrap();
        assert!(!art.update());
        art.select(Some(&a));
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
            .set_len(MAX_BYTES + 1)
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
