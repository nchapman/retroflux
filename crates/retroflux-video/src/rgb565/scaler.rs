use super::{Geometry, Scale, SoftwareVideo, SourcePixel, Viewport};
use crate::{Rotation, SoftwareImage as Image};

/// Cached sampling grid and RGB565 scanlines. Never retains a game's pixels
/// for use on a subsequent draw; repeats redraw from the retained source.
#[derive(Default)]
pub struct Rgb565Scaler {
    grid: Option<Grid>,
    columns: Columns,
    bands: Vec<(Sample, usize)>,
    lines: [Vec<u16>; 2],
    mixed: Vec<u16>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Grid {
    size: (u32, u32),
    frame: (u32, u32),
    rotation: Rotation,
    rect: Viewport,
}

impl Grid {
    fn fills_surface(self) -> bool {
        self.rotation.turns() == 0 && (self.rect.width, self.rect.height) == self.size
    }

    pub(super) fn one_to_one(self) -> bool {
        self.fills_surface() && self.frame == self.size
    }

    pub(super) fn from_video(
        size: (u32, u32),
        video: &mut SoftwareVideo,
        geometry: Geometry,
        scale: Scale,
    ) -> Result<(Self, Image<'_>), &'static str> {
        let rotation = video.rotation();
        let (w, h, image) = video.image()?;
        let frame = (w, h);
        let rect = rotation
            .fit(size, frame, geometry, scale)
            .ok_or("invalid video viewport")?;
        Ok((
            Self {
                size,
                frame,
                rotation,
                rect,
            },
            image,
        ))
    }
}

impl Rgb565Scaler {
    pub(super) fn surface(
        &mut self,
        surface: &mut super::Rgb565<'_>,
        video: &mut SoftwareVideo,
        geometry: Geometry,
        scale: Scale,
    ) -> Result<(), &'static str> {
        let (grid, image) = Grid::from_video(surface.size, video, geometry, scale)?;
        // Full-surface exact multiples can write top down into the target
        // without first copying the source through scratch scanlines.
        if grid.fills_surface()
            && grid.size.0.is_multiple_of(grid.frame.0)
            && grid.size.1.is_multiple_of(grid.frame.1)
        {
            match image {
                Image::Rgb565(pixels) => surface.repeat(grid.frame, pixels),
                Image::Rgba(pixels) => surface.repeat(grid.frame, pixels),
            }
            return Ok(());
        }
        let mut rows = surface.pixels.chunks_mut(surface.stride).rev();
        self.render(grid, image, |line, count| {
            for row in rows.by_ref().take(count) {
                row[..line.len()].copy_from_slice(line);
            }
        })
    }

    /// Emit the entire logical surface bottom to top, including black bars.
    /// Each callback gets a left-to-right row and the number of consecutive
    /// copies to write. This lets an upside-down display expand a row just
    /// once, without reading display memory or staging a whole frame.
    pub fn rows_bottom_up(
        &mut self,
        size: (u32, u32),
        video: &mut SoftwareVideo,
        geometry: Geometry,
        scale: Scale,
        write: impl FnMut(&[u16], usize),
    ) -> Result<(), &'static str> {
        let (grid, image) = Grid::from_video(size, video, geometry, scale)?;
        self.render(grid, image, write)
    }

    pub(super) fn render(
        &mut self,
        grid: Grid,
        image: Image<'_>,
        write: impl FnMut(&[u16], usize),
    ) -> Result<(), &'static str> {
        if self.grid != Some(grid) {
            self.prepare(grid)?;
        }
        match image {
            Image::Rgb565(pixels) => self.draw(grid, pixels, write),
            Image::Rgba(pixels) => self.draw(grid, pixels, write),
        }
        Ok(())
    }

    fn prepare(&mut self, grid: Grid) -> Result<(), &'static str> {
        let Grid {
            size,
            frame,
            rotation,
            rect,
        } = grid;
        // Bound scratch even for callers without a backing surface. Allocate
        // for the visible grid only, not for an oversized crop or source.
        if size.0.max(size.1) > 1 << 20 {
            return Err("RGB565 sampling grid too large");
        }
        let (w, h) = rotation.size(frame);
        let full = rotation.turns() == 0 && rect.width <= size.0;
        self.columns = Columns::new(w, rect.width, size.0, full);
        self.bands.clear();
        for sample in samples(h, rect.height, size.1) {
            if let Some((last, count)) = self.bands.last_mut()
                && *last == sample
            {
                *count += 1;
            } else {
                self.bands.push((sample, 1));
            }
        }
        for line in self.lines.iter_mut().chain([&mut self.mixed]) {
            line.resize(size.0 as usize, 0);
            line.fill(0);
        }
        self.grid = Some(grid);
        Ok(())
    }

    fn draw(
        &mut self,
        grid: Grid,
        pixels: &[impl SourcePixel],
        mut write: impl FnMut(&[u16], usize),
    ) {
        let rect = grid.rect;
        let left = rect.x.max(0) as usize;
        let right = left + rect.width.min(grid.size.0) as usize;
        let top = rect.y.max(0) as usize;
        let bottom = grid.size.1.saturating_sub(rect.height) as usize - top;
        if bottom > 0 {
            self.mixed.fill(0);
            write(&self.mixed, bottom);
        }
        // At most two adjacent source rows contribute. Index by parity so a
        // boundary reuses both horizontal results, even for scales below 2x.
        let mut cached = [None; 2];
        for &(Sample { first, next }, count) in self.bands.iter().rev() {
            for y in first..=first + u32::from(next != 0) {
                let slot = (y % 2) as usize;
                if cached[slot] != Some(y) {
                    self.columns
                        .draw(grid, pixels, y, &mut self.lines[slot][left..right]);
                    cached[slot] = Some(y);
                }
            }
            let a = &self.lines[(first % 2) as usize];
            if next == 0 {
                write(a, count);
            } else {
                let b = &self.lines[1 - (first % 2) as usize];
                for ((out, &a), &b) in self.mixed.iter_mut().zip(a).zip(b) {
                    *out = blend(a, b, next);
                }
                write(&self.mixed, count);
            }
        }
        if top > 0 {
            self.mixed.fill(0);
            write(&self.mixed, top);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    first: u32,
    /// Fraction of the destination pixel covered by the next source pixel, /256.
    next: u16,
}

fn weight(part: u64, whole: u64) -> u16 {
    ((part * 256 + whole / 2) / whole) as u16
}

fn samples(source: u32, extent: u32, surface: u32) -> impl Iterator<Item = Sample> {
    let skip = extent.saturating_sub(surface) / 2;
    let n = u64::from(source);
    let d = u64::from(extent);
    (skip..skip + extent.min(surface)).map(move |i| {
        let start = u64::from(i) * n;
        if n > d {
            // Reductions retain nearest center sampling on that axis.
            return Sample {
                first: ((start + n / 2) / d) as u32,
                next: 0,
            };
        }
        let first = start / d;
        let overlap = (first + 1) * d - start;
        Sample {
            first: first as u32,
            next: 256 - weight(overlap.min(n), n),
        }
    })
}

// Round only after adding both contributions. Even green fits in 16 bits.
fn blend(a: u16, b: u16, next: u16) -> u16 {
    let channel = |a: u16, b: u16| (a * (256 - next) + b * next + 128) >> 8;
    channel(a >> 11, b >> 11) << 11
        | channel((a >> 5) & 63, (b >> 5) & 63) << 5
        | channel(a & 31, b & 31)
}

#[derive(Default)]
enum Columns {
    #[default]
    Integer,
    Spans(Spans),
    Mapped(Vec<Sample>),
}

impl Columns {
    fn new(source: u32, extent: u32, surface: u32, full: bool) -> Self {
        if full && extent.is_multiple_of(source) {
            Self::Integer
        } else if full && (1..4).contains(&(extent / source)) {
            Self::Spans(Spans::new(source, extent))
        } else {
            Self::Mapped(samples(source, extent, surface).collect())
        }
    }

    fn draw(&mut self, grid: Grid, pixels: &[impl SourcePixel], y: u32, dst: &mut [u16]) {
        if let Self::Mapped(columns) = self {
            let get = |x| pixels[grid.rotation.source_index(grid.frame, x, y)].rgb565();
            for (out, &Sample { first, next }) in dst.iter_mut().zip(columns.iter()) {
                let a = get(first);
                *out = if next == 0 {
                    a
                } else {
                    blend(a, get(first + 1), next)
                };
            }
            return;
        }
        let width = grid.frame.0 as usize;
        let start = y as usize * width;
        let src = &pixels[start..start + width];
        if let Self::Spans(spans) = self {
            spans.draw(src, dst);
        } else {
            super::scale_row(src, dst);
        }
    }
}

// Common 1–4x handheld enlargements: compute one edge per source pixel in
// contiguous arrays, leaving the compiler a simple vectorizable blend loop.
struct Spans {
    starts: Vec<usize>,
    previous: Vec<u16>,
    edges: Vec<u16>,
}

impl Spans {
    fn new(source: u32, extent: u32) -> Self {
        let n = u64::from(source);
        let (starts, previous) = (0..n)
            .map(|i| {
                let start = i * u64::from(extent);
                ((start / n) as usize, weight(start % n, n))
            })
            .unzip();
        Self {
            starts,
            previous,
            edges: vec![0; source as usize],
        }
    }

    fn draw(&mut self, src: &[impl SourcePixel], dst: &mut [u16]) {
        self.edges[0] = src[0].rgb565();
        for (((out, &t), &a), &b) in self.edges[1..]
            .iter_mut()
            .zip(&self.previous[1..])
            .zip(src)
            .zip(&src[1..])
        {
            *out = blend(b.rgb565(), a.rgb565(), t);
        }
        match dst.len().div_ceil(src.len()) {
            2 => self.fill::<2>(src, dst),
            3 => self.fill::<3>(src, dst),
            _ => self.fill::<4>(src, dst),
        }
    }

    fn fill<const N: usize>(&self, src: &[impl SourcePixel], dst: &mut [u16]) {
        // Starts are floor(i * scale). A short run's last store is replaced
        // by the next edge; the final run is always exactly ceil(scale).
        for ((&start, &edge), &p) in self.starts.iter().zip(&self.edges).zip(src) {
            let run = &mut dst[start..start + N];
            run.fill(p.rgb565());
            run[0] = edge;
        }
    }
}
