//! Theme images are read, scaled and tinted once, off the menu thread.
mod effects;
pub(super) use effects::Raster;
use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, mpsc};
use std::thread;

use resvg::{tiny_skia, usvg};
use retroflux_browser::raster;
use retroflux_library::MediaKey;
use rxrust::prelude::{Observable, ObservableFactory, Observer, Shared, SharedSubjectMutRef};

const MAX_PATH_BYTES: usize = 4096;
// Cached artwork survives driver switches, so even a Vulkan-first handheld
// must fit the GLES glyph atlas without rerasterizing the library.
const RASTER_LIMIT: u32 = if cfg!(all(
    feature = "gpu",
    not(feature = "gles"),
    target_pointer_width = "64"
)) {
    1024
} else {
    512
};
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

impl Raster {
    // Dynamic media shares static image effects, but its normal path is
    // zero-copy: opacity and rotation are applied by the compositor.
    pub(super) fn decorate(&self, width: u32, height: u32, pixels: &mut Arc<[u8]>) {
        if self.tint == u32::MAX
            && self.end.is_none()
            && self.saturation == 1.
            && self.brightness == 0.
            && self.radius == 0.
        {
            return;
        }
        let mut size = Size {
            width,
            height,
            aspect: width as f32 / height as f32,
        };
        let mut bytes = pixels.to_vec();
        self.apply(&mut size, &mut bytes);
        *pixels = bytes.into();
    }
}

#[derive(Clone, PartialEq)]
enum Source<'a> {
    Theme(Cow<'a, Path>),
    Media(Cow<'a, Path>, MediaKey<'a>),
    Manual(MediaKey<'a>),
}

type Request = Lookup<'static>;

#[derive(Clone, PartialEq)]
struct Lookup<'a> {
    source: Source<'a>,
    raster: Raster,
}

impl Lookup<'_> {
    fn into_owned(self) -> Request {
        let source = match self.source {
            Source::Theme(path) => Source::Theme(Cow::Owned(path.into_owned())),
            Source::Media(path, media) => {
                Source::Media(Cow::Owned(path.into_owned()), media.into_owned())
            }
            Source::Manual(media) => Source::Manual(media.into_owned()),
        };
        Request {
            source,
            raster: self.raster,
        }
    }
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

// Keep the decoded size, not the pixels, for visible requests that didn't fit.
struct Overflow {
    request: Request,
    bytes: usize,
    last_frame: u64,
}

struct Demand(SharedSubjectMutRef<'static, Assets, Infallible>);

impl Default for Demand {
    fn default() -> Self {
        let supply: SharedSubjectMutRef<'static, Assets, Infallible> = Shared::subject_mut_ref();
        // Only a new layout can revoke interest. Replies refill the same
        // viewport without changing the lifetime of other in-flight reads.
        supply
            .clone()
            .distinct_until_key_changed(|a| a.frame)
            .subscribe(Assets::retire_unseen);
        // Both layout and replies can expose capacity. A full pipeline sleeps
        // until a reply; overflow competes for space only when otherwise idle.
        supply
            .clone()
            .filter(|a| a.active.len() < PIPELINE && !a.waiting.is_empty())
            .subscribe(Assets::dispatch);
        supply
            .clone()
            .filter(|a| a.active.is_empty() && a.waiting.is_empty() && !a.overflow.is_empty())
            .subscribe(|a| {
                if let Some(index) = a.retry_index() {
                    a.waiting.push_back(a.overflow.swap_remove(index).request);
                    a.dispatch();
                }
            });
        Self(supply)
    }
}

#[derive(Default)]
pub(super) struct Assets {
    demand: Demand,
    wake: super::Wake,
    overflow: Vec<Overflow>,
    cache: Vec<Entry>,
    frame: u64,
    bytes: usize,
    waiting: VecDeque<Request>,
    focus: Option<PathBuf>,
    deferred: bool,
    // Keep a slot for invalidated requests until their ordered replies arrive.
    active: VecDeque<Option<(Arc<Request>, u64)>>,
    worker: Option<Worker>,
}

impl Assets {
    pub fn new(wake: super::Wake) -> Self {
        Self {
            wake,
            ..Default::default()
        }
    }

    pub fn retry_media(&mut self, paths: &[PathBuf]) {
        let changed = |request: &Request| matches!(&request.source, Source::Media(path, _) if paths.iter().any(|p| p == path.as_ref()));
        // An existing fallback may have been superseded by a higher priority
        // image. Drop hits as well as misses, but never unrelated theme assets.
        self.cache.retain(|entry| {
            if !changed(&entry.request) {
                return true;
            }
            self.bytes -= entry.asset.as_ref().map_or(0, Asset::bytes);
            false
        });
        self.overflow.retain(|entry| !changed(&entry.request));
        self.waiting.retain(|request| !changed(request));
        for slot in &mut self.active {
            if slot.as_ref().is_some_and(|(request, _)| changed(request)) {
                *slot = None;
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.overflow.retain(|e| e.last_frame == self.frame);
        self.waiting.clear();
        self.focus = None;
        self.deferred = false;
        self.frame += 1;
    }

    pub fn focus(&mut self, path: &Path) {
        self.focus = Some(path.to_owned());
    }

    // Like RetroArch 4e43908 gfx_thumbnail_cancel_pending_requests, discard
    // obsolete work before decoding. Keep ordered reply slots, not ownership
    // of the requests. The worker can finish a decode it already started.
    fn retire_unseen(&mut self) {
        for slot in &mut self.active {
            if matches!(slot, Some((_, seen)) if *seen != self.frame) {
                *slot = None;
            }
        }
    }

    pub fn publish_demand(&mut self) {
        self.demand.0.clone().next(self);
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

    pub fn media(&mut self, path: &Path, media: MediaKey<'_>, raster: Raster) -> Option<Bitmap> {
        self.image(Source::Media(path.into(), media), raster)
    }

    pub fn manual(&mut self, media: MediaKey<'_>) -> Option<bool> {
        let Asset::Manual(available) = self.lookup(Lookup {
            source: Source::Manual(media),
            raster: Raster::new([0, 0], 0, false),
        })?
        else {
            return None;
        };
        Some(available)
    }

    fn image(&mut self, source: Source<'_>, raster: Raster) -> Option<Bitmap> {
        let Asset::Image(bitmap) = self.lookup(Lookup { source, raster })? else {
            return None;
        };
        Some(bitmap)
    }

    fn lookup(&mut self, request: Lookup<'_>) -> Option<Asset> {
        if let Some(entry) = self.cache.iter_mut().rfind(|e| e.request == request) {
            entry.last_frame = self.frame;
            return entry.asset.clone();
        }
        if let Some(entry) = self.overflow.iter_mut().find(|e| e.request == request) {
            entry.last_frame = self.frame;
            return None;
        }
        if let Some((_, seen)) = self
            .active
            .iter_mut()
            .flatten()
            .find(|(r, _)| **r == request)
        {
            *seen = self.frame;
        } else if !self.waiting.iter().any(|queued| *queued == request) {
            // Borrow until admission: hits, cached misses and in-flight
            // matches all keep their existing owned paths.
            let request = request.into_owned();
            // Grids and carousels paint the selected card last. Reserve its
            // place even on a very large grid, preserving imageType order.
            let focused = |r: &Request| matches!(&r.source, Source::Media(path, _) if Some(path.as_ref()) == self.focus.as_deref());
            let position = if focused(&request) {
                self.waiting.iter().take_while(|r| focused(r)).count()
            } else {
                self.waiting.len()
            };
            if self.waiting.len() == MAX_WAITING {
                self.deferred = true;
                if position == MAX_WAITING {
                    return None;
                }
                self.waiting.pop_back();
            }
            self.waiting.insert(position, request);
        }
        None
    }

    pub fn pending(&self) -> bool {
        self.active.iter().any(Option::is_some)
            || !self.waiting.is_empty()
            || self.retry_index().is_some()
    }

    // Only after layout do we know which residents can be evicted, regardless
    // of draw order. Count failures and manual probes as slots but not bytes.
    fn retry_index(&self) -> Option<usize> {
        if self.overflow.is_empty() {
            return None;
        }
        let mut slots = MAX_ENTRIES;
        let mut bytes = CACHE_BYTES;
        for entry in self.cache.iter().filter(|e| e.last_frame == self.frame) {
            slots -= 1;
            bytes -= entry.asset.as_ref().map_or(0, Asset::bytes);
        }
        if slots == 0 {
            return None;
        }
        self.overflow
            .iter()
            .position(|e| e.last_frame == self.frame && e.bytes <= bytes)
    }

    // A small pipeline amortizes host wakeups. The rest of the backlog is
    // replaced at each layout instead of blocking the next selection.
    fn dispatch(&mut self) {
        while self.active.len() < PIPELINE
            && let Some(request) = self.waiting.pop_front()
        {
            let request = Arc::new(request);
            if self.worker.is_none() {
                self.worker = Worker::start(self.wake.clone());
            }
            if self
                .worker
                .as_ref()
                .is_some_and(|w| w.requests.try_send(Arc::downgrade(&request)).is_ok())
            {
                self.active.push_back(Some((request, self.frame)));
            } else {
                self.worker = None;
                self.active.clear();
                self.waiting.clear();
            }
        }
    }

    pub fn update(&mut self) -> bool {
        if self.active.is_empty()
            && self.waiting.is_empty()
            && self.overflow.is_empty()
            && !self.deferred
        {
            return false;
        }
        let mut changed = false;
        for _ in 0..PIPELINE {
            if self.active.is_empty() {
                break;
            }
            changed |= self.receive();
        }
        self.publish_demand();
        // Even an entirely negative batch can uncover later artwork. Refill
        // from a fresh layout once drained, but only while we can remember
        // the result (including images that exceed the visible byte budget).
        if self.active.is_empty() && std::mem::take(&mut self.deferred) {
            changed |= self.worker.is_some()
                && (self.overflow.len() < MAX_ENTRIES
                    || self.overflow.iter().any(|e| e.last_frame != self.frame))
                && (self.cache.len() < MAX_ENTRIES
                    || self.cache.iter().any(|e| e.last_frame != self.frame));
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
        let slot = self.active.pop_front().flatten();
        slot.is_some_and(|(request, _)| self.insert(Arc::unwrap_or_clone(request), asset))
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
                if self.overflow.len() < MAX_ENTRIES {
                    self.overflow.push(Overflow {
                        request,
                        bytes: size,
                        last_frame: self.frame,
                    });
                }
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
    requests: mpsc::SyncSender<Weak<Request>>,
    results: mpsc::Receiver<Option<Asset>>,
}

impl Worker {
    fn start(wake: super::Wake) -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Weak<Request>>(PIPELINE);
        let (tx, results) = mpsc::sync_channel(PIPELINE);
        thread::Builder::new()
            .name("retroflux-images".into())
            .spawn(move || {
                while let Ok(request) = rx.recv() {
                    let asset = request.upgrade().and_then(|request| request.load());
                    if tx.send(asset).is_err() {
                        break;
                    }
                    wake.post();
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}

impl Request {
    fn load(&self) -> Option<Asset> {
        match &self.source {
            Source::Theme(path) => self.load_image(path),
            Source::Media(_, media) => media.find_map(|path| {
                let image = self.load_image(path)?;
                #[cfg(feature = "artwork-bench")]
                if let Some(report) = retroflux_browser::ARTWORK_DECODED.get() {
                    report(path);
                }
                Some(image)
            }),
            Source::Manual(media) => Some(Asset::Manual(media.resolve().is_some())),
        }
    }

    fn load_image(&self, path: &Path) -> Option<Asset> {
        let bytes = raster::read(path)?;
        let (mut size, mut pixels) = self.decode(&bytes).or_else(|| match self.source {
            Source::Theme(_) => self.svg(&bytes),
            _ => None,
        })?;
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

    fn decode(&self, bytes: &[u8]) -> Option<(Size, Vec<u8>)> {
        let image = raster::decode(bytes, raster::MAX_SIDE, |w, h| {
            let size = self.size(w as f32, h as f32);
            (!self.raster.nearest).then_some([size.width, size.height])
        })?;
        let [w, h] = image.original;
        let size = self.size(w as f32, h as f32);
        Some((
            size,
            size.resize(image.width, image.height, image.pixels, self.raster.nearest)?,
        ))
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
        // Bilinear filtering alone skips entire rows and columns when
        // reducing large artwork. Pre-filter in place on the image worker;
        // no extra full-size buffer, mip chain or per-frame sampling.
        let (mut w, mut h) = (w, h);
        while w >= 2 * self.width
            && h >= 2 * self.height
            && (w > 2 * self.width || h > 2 * self.height)
        {
            (w, h) = halve(&mut pixels, w, h);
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

// Average premultiplied 2x2 blocks, extending odd edges by one pixel.
// Each destination precedes the next unread block, so rows can alias.
fn halve(pixels: &mut Vec<u8>, w: u32, h: u32) -> (u32, u32) {
    let (width, height) = (w.div_ceil(2), h.div_ceil(2));
    let data = pixels.as_chunks_mut::<4>().0;
    for y in 0..height {
        let top = y * 2 * w;
        let bottom = top + if 2 * y + 1 < h { w } else { 0 };
        for x in 0..width {
            let left = x * 2;
            let right = (left + 1).min(w - 1);
            let a = data[(top + left) as usize];
            let b = data[(top + right) as usize];
            let c = data[(bottom + left) as usize];
            let d = data[(bottom + right) as usize];
            data[(y * width + x) as usize] = std::array::from_fn(|i| {
                ((a[i] as u16 + b[i] as u16 + c[i] as u16 + d[i] as u16 + 2) / 4) as u8
            });
        }
    }
    pixels.truncate((width * height * 4) as usize);
    (width, height)
}

#[cfg(test)]
mod tests;
