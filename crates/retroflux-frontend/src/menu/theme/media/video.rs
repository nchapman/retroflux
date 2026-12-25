//! Local AVC previews only. Like ES-DE 0b2897d (VideoFFmpegComponent.cpp),
//! keep frame duration separate from presentation time. Unlike RetroArch
//! 69a4f0e (cores/libretro-ffmpeg/ffmpeg_core.c), there's no audio clock.
mod avc;
mod mp4;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use rusty_h264_common::YuvFrame;

use super::Picture;

const MAX_REORDER: usize = 4;

pub(super) struct Video {
    file: File,
    decoder: avc::Avc,
    samples: std::vec::IntoIter<mp4::Sample>,
    packet: Vec<u8>,
    target: [u32; 2],
    pending: Vec<(usize, Picture, Duration)>,
    display: usize,
    count: usize,
}

impl Video {
    pub(super) fn open(path: &Path, target: [u32; 2]) -> Option<Self> {
        if target.contains(&0) || !path.is_file() {
            return None;
        }
        let mut file = File::open(path).ok()?;
        let (decoder, samples) = mp4::open(&mut file)?;
        Some(Self {
            file,
            decoder,
            count: samples.len(),
            samples: samples.into_iter(),
            packet: Vec::new(),
            target: target.map(|side| side.min(512)),
            pending: Vec::new(),
            display: 0,
        })
    }

    pub(super) fn finished(&self) -> bool {
        self.display == self.count
    }

    pub(super) fn next(&mut self) -> Option<(Picture, Duration)> {
        // Keep only scaled pictures while waiting for earlier B frames.
        loop {
            if let Some(i) = self.pending.iter().position(|p| p.0 == self.display) {
                self.display += 1;
                let (_, picture, duration) = self.pending.swap_remove(i);
                return Some((picture, duration));
            }
            if self.pending.len() > MAX_REORDER {
                return None;
            }
            let sample = self.samples.next()?;
            self.packet.resize(sample.size, 0);
            self.file.seek(SeekFrom::Start(sample.offset)).ok()?;
            self.file.read_exact(&mut self.packet).ok()?;
            let frame = self.decoder.decode(&self.packet)?;
            let picture = scale(&frame, self.target);
            self.decoder.recycle(frame);
            self.pending
                .push((sample.display, picture, sample.duration));
        }
    }
}

// Sample the cropped 4:2:0 planes directly, never allocate a full-size RGBA
// intermediate. Assume square pixels and limited-range BT.601 for previews.
fn scale(frame: &YuvFrame, [w, h]: [u32; 2]) -> Picture {
    let (sw, sh) = (frame.width as u32, frame.height as u32);
    let width = w.min(sw).min((h * sw + sh / 2) / sh).max(1);
    let height = h.min(sh).min((w * sh + sw / 2) / sw).max(1);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    let channel = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
    for row in 0..height {
        let y = (2 * row + 1) * sh / (2 * height);
        for col in 0..width {
            let x = (2 * col + 1) * sw / (2 * width);
            let uv = ((y / 2) * (sw / 2) + x / 2) as usize;
            let luma = 298 * (i32::from(frame.y[(y * sw + x) as usize]) - 16);
            let u = i32::from(frame.u[uv]) - 128;
            let v = i32::from(frame.v[uv]) - 128;
            pixels.extend_from_slice(&[
                channel(luma + 409 * v),
                channel(luma - 100 * u - 208 * v),
                channel(luma + 516 * u),
                255,
            ]);
        }
    }
    Picture {
        width,
        height,
        pixels: pixels.into(),
    }
}

#[cfg(test)]
pub(in crate::menu::theme) mod tests;
