use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use gif::{ColorOutput, DecodeOptions, DisposalMethod, MemoryLimit};
use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use super::{Animation, MAX_DURATION_NS, Source, picture, size};

const MAX_CANVAS: u32 = 1024 * 1024;
const CACHE_PIXELS: u32 = if cfg!(target_pointer_width = "32") {
    1024 * 1024
} else {
    2 * 1024 * 1024
};

pub(super) fn decode(data: &[u8], target: [u32; 2]) -> Option<Animation> {
    let start = Instant::now();
    let mut options = DecodeOptions::new();
    options.set_memory_limit(MemoryLimit::Bytes(NonZeroU64::new(4 * MAX_CANVAS as u64)?));
    options.check_frame_consistency(true);
    options.set_color_output(ColorOutput::RGBA);
    // Count compressed frames first: fit a complete, random-access loop into
    // the cache, even when most frames are small deltas on a large canvas.
    options.skip_frame_decoding(true);
    let mut headers = options.clone().read_info(data).ok()?;
    let (w, h) = (u32::from(headers.width()), u32::from(headers.height()));
    if w * h > MAX_CANVAS || w.max(h) > 4096 {
        return None;
    }
    let mut times = vec![0];
    let mut work = 0;
    while let Some(frame) = headers.read_next_frame().ok()? {
        work += u32::from(frame.width) * u32::from(frame.height);
        let delay = if frame.delay == 0 {
            10
        } else {
            frame.delay.max(2)
        };
        let end = times.last()? + u64::from(delay) * 10_000_000;
        if times.len() > 512
            || end > MAX_DURATION_NS
            || work > 24 * MAX_CANVAS
            || start.elapsed() > Duration::from_secs(2)
        {
            return None;
        }
        times.push(end);
    }
    drop(headers);
    let count = times.len() as u32 - 1;
    let budget = CACHE_PIXELS.checked_div(count)?;
    let scale = (budget as f64 / (w * h) as f64).sqrt().min(1.);
    let [mut width, mut height] = size([w, h], target, scale)?;
    if width * height > budget {
        if width >= height {
            width = budget / height;
        } else {
            height = budget / width;
        }
    }
    let mut pictures = Vec::with_capacity(count as usize);
    let mut canvas = Pixmap::new(w, h)?;
    let transform = Transform::from_scale(width as f32 / w as f32, height as f32 / h as f32);
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    options.skip_frame_decoding(false);
    let mut decoder = options.read_info(data).ok()?;
    for _ in 0..count {
        let frame = decoder.read_next_frame().ok()??;
        let left = usize::from(frame.left);
        let top = usize::from(frame.top);
        let stride = usize::from(frame.width) * 4;
        if stride == 0 || frame.height == 0 || start.elapsed() > Duration::from_secs(2) {
            return None;
        }
        let mut saved = if frame.dispose == DisposalMethod::Previous {
            Vec::with_capacity(stride * usize::from(frame.height))
        } else {
            Vec::new()
        };
        let row = |y| ((top + y) * w as usize + left) * 4;
        for (y, src) in frame.buffer.chunks_exact(stride).enumerate() {
            let dst = canvas.data_mut().get_mut(row(y)..row(y) + stride)?;
            if frame.dispose == DisposalMethod::Previous {
                saved.extend_from_slice(dst);
            }
            for (to, from) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
            {
                if from[3] != 0 {
                    *to = *from;
                }
            }
        }
        let mut scaled = Pixmap::new(width, height)?;
        scaled.draw_pixmap(0, 0, canvas.as_ref(), &paint, transform, None);
        pictures.push(picture(scaled));
        // For transparent overlays the logical background is clear, not the
        // palette's background index. Dispose just the frame rectangle.
        if matches!(
            frame.dispose,
            DisposalMethod::Background | DisposalMethod::Previous
        ) {
            for y in 0..usize::from(frame.height) {
                let dst = canvas.data_mut().get_mut(row(y)..row(y) + stride)?;
                if frame.dispose == DisposalMethod::Background {
                    dst.fill(0);
                } else {
                    dst.copy_from_slice(saved.get(y * stride..(y + 1) * stride)?);
                }
            }
        }
    }
    Some(Animation {
        times,
        source: Source::Gif(pictures),
    })
}
