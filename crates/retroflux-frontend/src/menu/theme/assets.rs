//! Theme images are read, scaled and tinted once, off the menu thread.
mod effects;
pub(super) use effects::Raster;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;

use resvg::{tiny_skia, usvg};
use retroflux_library::Media;
use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::{JpegDecoder, JpegScale};

const MAX_PATH_BYTES: usize = 4096;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;
// Native GPU textures don't compete for space in the handheld glyph atlas.
const RASTER_LIMIT: u32 = if cfg!(all(feature = "gpu", target_pointer_width = "64")) {
    1024
} else {
    512
};
const MAX_PIXELS: u32 = 2048 * 2048;
const MAX_ENTRIES: usize = 128;
const MAX_WAITING: usize = 64;
const CACHE_BYTES: usize = if cfg!(target_pointer_width = "32") {
    4 * 1024 * 1024
} else {
    16 * 1024 * 1024
};

#[derive(Clone)]
pub(super) struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
    pub aspect: f32,
}

#[derive(Clone, PartialEq)]
enum Source {
    Theme(PathBuf),
    Media(Media),
    Manual(Media),
}

#[derive(Clone, PartialEq)]
struct Request {
    source: Source,
    raster: Raster,
}

#[derive(Clone)]
enum Asset {
    Image(Bitmap),
    Manual(bool),
}

impl Asset {
    fn bytes(&self) -> usize {
        match self {
            Self::Image(b) => b.pixels.len(),
            Self::Manual(_) => 0,
        }
    }
}

struct Entry {
    request: Request,
    // Cache failures too, so missing fallback media doesn't spin the worker.
    asset: Option<Asset>,
    last_frame: u64,
}

#[derive(Default)]
pub(super) struct Assets {
    cache: Vec<Entry>,
    frame: u64,
    bytes: usize,
    waiting: VecDeque<Request>,
    active: VecDeque<(Request, bool)>,
    worker: Option<Worker>,
}

impl Assets {
    pub fn begin_frame(&mut self) {
        self.waiting.clear();
        for (_, wanted) in &mut self.active {
            *wanted = false;
        }
        self.frame += 1;
    }

    pub fn get(
        &mut self,
        path: &Path,
        target: [u32; 2],
        tint: u32,
        nearest: bool,
    ) -> Option<Bitmap> {
        self.request(path, Raster::new(target, tint, nearest))
    }

    pub fn request(&mut self, path: &Path, raster: Raster) -> Option<Bitmap> {
        if path.as_os_str().len() > MAX_PATH_BYTES {
            return None;
        }
        self.image(Source::Theme(path.into()), raster)
    }

    pub fn media(&mut self, media: Media, raster: Raster) -> Option<Bitmap> {
        self.image(Source::Media(media), raster)
    }

    pub fn manual(&mut self, media: Media) -> Option<bool> {
        let Asset::Manual(available) = self.lookup(Request {
            source: Source::Manual(media),
            raster: Raster::new([0, 0], 0, false),
        })?
        else {
            return None;
        };
        Some(available)
    }

    fn image(&mut self, source: Source, raster: Raster) -> Option<Bitmap> {
        let Asset::Image(bitmap) = self.lookup(Request { source, raster })? else {
            return None;
        };
        Some(bitmap)
    }

    fn lookup(&mut self, request: Request) -> Option<Asset> {
        if let Some(entry) = self.cache.iter_mut().rfind(|e| e.request == request) {
            entry.last_frame = self.frame;
            return entry.asset.clone();
        }
        if let Some((_, wanted)) = self.active.iter_mut().find(|(r, _)| *r == request) {
            *wanted = true;
        } else if self.waiting.len() < MAX_WAITING && !self.waiting.contains(&request) {
            self.waiting.push_back(request);
            self.dispatch();
        }
        None
    }

    pub fn pending(&self) -> bool {
        !self.active.is_empty()
    }

    // A small pipeline amortizes host wakeups. The rest of the backlog is
    // replaced at each layout instead of blocking the next selection.
    fn dispatch(&mut self) {
        if self.active.len() >= PIPELINE {
            return;
        }
        let Some(request) = self.waiting.pop_front() else {
            return;
        };
        if self.worker.is_none() {
            self.worker = Worker::start();
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.requests.try_send(request.clone()).is_ok())
        {
            self.active.push_back((request, true));
        } else {
            self.worker = None;
            self.active.clear();
            self.waiting.clear();
        }
    }

    pub fn update(&mut self) -> bool {
        let mut changed = false;
        for _ in 0..PIPELINE {
            if !self.pending() {
                break;
            }
            changed |= self.receive();
        }
        changed
    }

    fn receive(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let asset = match worker.results.try_recv() {
            Ok(asset) => asset,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                self.active.clear();
                self.waiting.clear();
                return false;
            }
        };
        let Some((request, wanted)) = self.active.pop_front() else {
            return false;
        };
        self.dispatch();
        wanted && self.insert(request, asset)
    }

    fn insert(&mut self, request: Request, asset: Option<Asset>) -> bool {
        let size = asset.as_ref().map_or(0, Asset::bytes);
        while self.bytes + size > CACHE_BYTES || self.cache.len() >= MAX_ENTRIES {
            // Never evict visible images to make room for other visible images:
            // an over-budget view would otherwise reload and redraw forever.
            let Some((index, _)) = self
                .cache
                .iter()
                .enumerate()
                .filter(|(_, e)| e.last_frame != self.frame)
                .min_by_key(|(_, e)| e.last_frame)
            else {
                return false;
            };
            if let Some(old) = self.cache.swap_remove(index).asset {
                self.bytes -= old.bytes();
            }
        }
        self.bytes += size;
        let redraw = asset.is_some();
        self.cache.push(Entry {
            request,
            asset,
            last_frame: self.frame,
        });
        redraw
    }
}

const PIPELINE: usize = 4;

struct Worker {
    requests: mpsc::SyncSender<Request>,
    results: mpsc::Receiver<Option<Asset>>,
}

impl Worker {
    fn start() -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Request>(PIPELINE);
        let (tx, results) = mpsc::sync_channel(PIPELINE);
        thread::Builder::new()
            .name("retroflux-images".into())
            .spawn(move || {
                while let Ok(request) = rx.recv() {
                    if tx.send(request.load()).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}

impl Request {
    fn load(&self) -> Option<Asset> {
        let path = match &self.source {
            Source::Theme(path) => path.as_path(),
            Source::Media(media) => &media.resolve()?,
            Source::Manual(media) => return Some(Asset::Manual(media.resolve().is_some())),
        };
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
        fs::File::open(path)
            .ok()?
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_FILE {
            return None;
        }
        let (mut size, mut pixels) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            self.png(&bytes)?
        } else if bytes.starts_with(&[0xff, 0xd8]) {
            self.jpeg(&bytes)?
        } else if matches!(self.source, Source::Theme(_)) {
            self.svg(&bytes)?
        } else {
            return None;
        };
        self.raster.apply(&mut size, &mut pixels);
        // A tiny white spacer tinted by a theme often represents a full
        // screen panel. Keep the single color instead of uploading a texture.
        let uniform = self.raster.target != [0, 0]
            && pixels.as_chunks::<4>().0.iter().all(|p| p == &pixels[..4]);
        if uniform {
            pixels.truncate(4);
        }
        Some(Asset::Image(Bitmap {
            width: if uniform { 1 } else { size.width },
            height: if uniform { 1 } else { size.height },
            pixels: pixels.into(),
            aspect: size.aspect,
        }))
    }

    fn png(&self, bytes: &[u8]) -> Option<(Size, Vec<u8>)> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_limits(png::Limits {
            bytes: 16 * 1024 * 1024,
        });
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        decoder.ignore_checksums(false);
        decoder.set_transformations(
            png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
        );
        let (w, h) = decoder.read_header_info().ok()?.size();
        let size = self.raster_size(w, h)?;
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
                .flat_map(|&[g, a]| [g, g, g, a])
                .collect(),
            _ => return None,
        };
        Some((size, size.resize(w, h, rgba, self.raster.nearest)?))
    }

    fn jpeg(&self, bytes: &[u8]) -> Option<(Size, Vec<u8>)> {
        let options = DecoderOptions::default()
            .set_max_width(MAX_SIDE as usize)
            .set_max_height(MAX_SIDE as usize)
            .jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes), options);
        decoder.decode_headers().ok()?;
        let (w, h) = decoder.dimensions()?;
        let size = self.raster_size(w as u32, h as u32)?;
        // Use reduced IDCT for thumbnails, but don't blur pixel art.
        if !self.raster.nearest {
            for scale in [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half] {
                let Some((sw, sh)) = decoder.scaled_dimensions(scale) else {
                    break;
                };
                if sw >= size.width as usize && sh >= size.height as usize {
                    decoder.set_options(options.jpeg_set_scale(scale));
                    break;
                }
            }
        }
        let (w, h) = decoder.output_dimensions()?;
        let pixels = decoder.decode().ok()?;
        if pixels.len() != w * h * 4 {
            return None;
        }
        Some((
            size,
            size.resize(w as u32, h as u32, pixels, self.raster.nearest)?,
        ))
    }

    fn raster_size(&self, w: u32, h: u32) -> Option<Size> {
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
            return None;
        }
        Some(self.size(w as f32, h as f32))
    }

    fn size(&self, w: f32, h: f32) -> Size {
        if let Some(tile) = self.raster.tile {
            return Size::new(tile, w, h);
        }
        let [tw, th] = self.raster.target;
        let target = if self.raster.contain && tw > 0 && th > 0 {
            if tw as f32 / th as f32 > w / h {
                [0, th]
            } else {
                [tw, 0]
            }
        } else {
            self.raster.target
        };
        Size::new(target, w, h)
    }

    fn svg(&self, bytes: &[u8]) -> Option<(Size, Vec<u8>)> {
        if bytes.len() > 512 * 1024 {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let xml = usvg::roxmltree::Document::parse_with_options(
            text,
            usvg::roxmltree::ParsingOptions {
                allow_dtd: !text.contains("<!ENTITY"),
                nodes_limit: 8192,
                entity_resolver: None,
            },
        )
        .ok()?;
        // usvg expands <use> before rendering. Disallow nested references
        // and bound the work even if every instance copies the entire tree.
        let uses: Vec<_> = xml
            .descendants()
            .filter(|n| n.has_tag_name("use"))
            .collect();
        if uses.len() * xml.descendants().len() > 32768
            || uses.len() * bytes.len() > 2 * 1024 * 1024
        {
            return None;
        }
        let referenced: HashSet<_> = uses
            .iter()
            .flat_map(|node| node.attributes())
            .filter(|a| a.name() == "href")
            .filter_map(|a| a.value().trim().strip_prefix('#'))
            .collect();
        for node in uses {
            if node
                .ancestors()
                .filter_map(|n| n.attribute("id"))
                .any(|id| referenced.contains(id))
            {
                return None;
            }
        }
        let options = usvg::Options {
            max_depth: 32,
            ..Default::default()
        };
        let resolvers = usvg::Resolvers {
            image_href: usvg::ImageHrefResolver {
                resolve_string: Box::new(|_, _, _| None),
                resolve_data: Box::new(|_, _, _, _| None),
            },
        };
        let tree = usvg::Tree::from_xmltree(&xml, &options, &resolvers).ok()?;
        // Filter and pattern intermediate surfaces can dwarf the output.
        if !tree.filters().is_empty() || !tree.patterns().is_empty() {
            return None;
        }
        let (w, h) = (tree.size().width(), tree.size().height());
        if !(1e-4..=1e7).contains(&w) || !(1e-4..=1e7).contains(&h) {
            return None;
        }
        let size = self.size(w, h);
        let mut pixmap = tiny_skia::Pixmap::new(size.width, size.height)?;
        resvg::render(&tree, size.scale(w, h), &mut pixmap.as_mut());
        Some((size, pixmap.take_demultiplied()))
    }
}

#[derive(Clone, Copy)]
struct Size {
    width: u32,
    height: u32,
    aspect: f32,
}

impl Size {
    // ES-DE 0b2897d ImageComponent::resize: only infer unspecified axes.
    fn new(target: [u32; 2], width: f32, height: f32) -> Self {
        let aspect = width / height;
        let (w, h) = match target {
            [0, 0] => (width, height),
            [0, h] => (h as f32 * aspect, h as f32),
            [w, 0] => (w as f32, w as f32 / aspect),
            [w, h] => (w as f32, h as f32),
        };
        let scale = (RASTER_LIMIT as f32 / w.max(h)).min(1.0);
        Self {
            width: (w * scale).round().clamp(1.0, RASTER_LIMIT as f32) as u32,
            height: (h * scale).round().clamp(1.0, RASTER_LIMIT as f32) as u32,
            aspect,
        }
    }

    fn scale(self, w: f32, h: f32) -> tiny_skia::Transform {
        tiny_skia::Transform::from_scale(self.width as f32 / w, self.height as f32 / h)
    }

    fn resize(self, w: u32, h: u32, mut pixels: Vec<u8>, nearest: bool) -> Option<Vec<u8>> {
        if (w, h) == (self.width, self.height) {
            return Some(pixels);
        }
        if nearest {
            let mut output = Vec::with_capacity((self.width * self.height * 4) as usize);
            for y in 0..self.height {
                let row = ((2 * y + 1) * h / (2 * self.height)) * w;
                for x in 0..self.width {
                    let index = ((row + (2 * x + 1) * w / (2 * self.width)) * 4) as usize;
                    output.extend_from_slice(&pixels[index..index + 4]);
                }
            }
            return Some(output);
        }
        // Interpolate premultiplied colors to avoid halos at transparent edges.
        for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
            if *a != 255 {
                for c in [r, g, b] {
                    *c = ((*c as u16 * *a as u16 + 127) / 255) as u8;
                }
            }
        }
        let source = tiny_skia::PixmapRef::from_bytes(&pixels, w, h)?;
        let paint = tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..Default::default()
        };
        let mut out = tiny_skia::Pixmap::new(self.width, self.height)?;
        out.draw_pixmap(0, 0, source, &paint, self.scale(w as f32, h as f32), None);
        Some(out.take_demultiplied())
    }
}

#[cfg(test)]
mod tests;
