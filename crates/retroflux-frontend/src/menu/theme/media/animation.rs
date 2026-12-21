//! Worker-owned animation decoders. Never step through missed frames on a seek.
mod gif;
mod lottie;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use resvg::tiny_skia::Pixmap;

use super::Picture;

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DURATION_NS: u64 = 600_000_000_000;

pub(super) struct Animation {
    source: Source,
    // Frame boundaries in source nanoseconds, including zero and the end.
    times: Vec<u64>,
}

enum Source {
    Gif(Vec<Picture>),
    Lottie(Box<lottie::Lottie>),
}

impl Animation {
    pub(super) fn open(path: &Path, target: [u32; 2]) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let file = File::open(path).ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() || info.len() > MAX_BYTES {
            return None;
        }
        let mut data = Vec::with_capacity(info.len() as usize);
        file.take(MAX_BYTES + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 > MAX_BYTES {
            return None;
        }
        if data.starts_with(b"GIF") {
            gif::decode(&data, target)
        } else {
            // Velato's importer still indexes some property arrays directly.
            std::panic::catch_unwind(|| lottie::decode(&data, target)).ok()?
        }
    }

    pub(super) fn sample(
        &mut self,
        elapsed: Duration,
        speed: f32,
        direction: &str,
        iterations: u32,
    ) -> Option<(Picture, Option<Duration>)> {
        let (index, next) = frame_at(&self.times, elapsed, speed, direction, iterations);
        let picture = match &mut self.source {
            Source::Gif(pictures) => pictures.get(index)?.clone(),
            Source::Lottie(source) => source.render(index)?,
        };
        Some((picture, next))
    }
}

// ES-DE 0b2897d, es-core/src/components/{GIF,Lottie}AnimComponent.cpp:
// alternate plays both legs per iteration, without duplicating the endpoints.
fn frame_at(
    times: &[u64],
    elapsed: Duration,
    speed: f32,
    direction: &str,
    iterations: u32,
) -> (usize, Option<Duration>) {
    let last = times.len() - 2;
    if last == 0 {
        return (0, None);
    }
    let reverse = matches!(direction, "reverse" | "alternateReverse");
    let alternate = matches!(direction, "alternate" | "alternateReverse");
    let end = times[last + 1];
    let period = if alternate {
        end + times[last] - times[1]
    } else {
        end
    };
    let final_index = if reverse == alternate { last } else { 0 };
    let speed = f64::from(speed);
    let now = (elapsed.as_nanos() as f64 * speed) as u128;
    let loops = now / u128::from(period);
    if iterations != 0 && loops >= u128::from(iterations) {
        return (final_index, None);
    }
    let phase = (now % u128::from(period)) as u64;
    let returning = phase >= end;
    let position = match (reverse, returning) {
        (false, false) => phase,
        (true, false) => end - 1 - phase,
        (false, true) => times[last] - 1 - (phase - end),
        (true, true) => times[1] + (phase - end),
    };
    let index = times.partition_point(|t| *t <= position) - 1;
    if !alternate && iterations != 0 && loops + 1 == u128::from(iterations) && index == final_index
    {
        return (index, None);
    }
    let remaining = if reverse != returning {
        position + 1 - times[index]
    } else {
        times[index + 1] - position
    };
    let deadline = ((now + u128::from(remaining)) as f64 / speed).ceil() as u64;
    (index, Some(Duration::from_nanos(deadline)))
}

fn size([w, h]: [u32; 2], target: [u32; 2], scale_limit: f64) -> Option<[u32; 2]> {
    if w == 0 || h == 0 {
        return None;
    }
    let [x, y] = target.map(|v| if v == 0 { 512. } else { v.min(512) as f64 });
    let scale = (x / w as f64).min(y / h as f64).min(scale_limit);
    Some([w, h].map(|v| (v as f64 * scale).round().max(1.) as u32))
}

fn picture(mut pixmap: Pixmap) -> Picture {
    let (width, height) = (pixmap.width(), pixmap.height());
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Picture {
        width,
        height,
        pixels: pixmap.take().into(),
    }
}
