//! Compare entire ordered runs. A single exact trajectory must explain each
//! channel; do not synthesize an oracle by switching controls every frame.
use std::sync::Arc;

use serde::Serialize;

const TILE: usize = 8;
const STRETCH: usize = 8;

#[derive(Default)]
struct Picture {
    id: [u8; 32],
    size: (usize, usize),
    tiles: Vec<[u8; 4]>,
}

impl Picture {
    // The input is Capture's normalized screen, not a thumbnail or the core's
    // pitched framebuffer. Neither padding nor the presentation count is visible.
    fn new(screen: &[u8]) -> Result<Self, &'static str> {
        if screen.is_empty() {
            return Ok(Self::default());
        }
        let (header, pixels) = screen
            .split_first_chunk::<12>()
            .ok_or("short worker screen header")?;
        let width = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let height = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        // The peer bounds the message size. Never allocate from its header alone.
        if pixels.is_empty()
            || width.checked_mul(height).and_then(|n| n.checked_mul(4)) != Some(pixels.len())
        {
            return Err("invalid worker screen dimensions");
        }
        let mut tiles = Vec::with_capacity(width.div_ceil(TILE) * height.div_ceil(TILE));
        for top in (0..height).step_by(TILE) {
            for left in (0..width).step_by(TILE) {
                let w = TILE.min(width - left);
                let h = TILE.min(height - top);
                let mut sum = [0u32; 4];
                for y in top..top + h {
                    let start = (y * width + left) * 4;
                    let row = pixels[start..start + w * 4].as_chunks::<4>().0;
                    for &[r, g, b, _] in row {
                        sum[0] += u32::from(r);
                        sum[1] += u32::from(g);
                        sum[2] += u32::from(b);
                    }
                    // Horizontal detail distinguishes e.g. a flat gray replacement
                    // from a high-frequency texture with the same average color.
                    for pair in row.windows(2) {
                        for (&a, &b) in pair[0][..3].iter().zip(&pair[1]) {
                            sum[3] += u32::from(a.abs_diff(b));
                        }
                    }
                }
                sum[3] /= 3;
                tiles.push(sum.map(|v| (v / (w * h) as u32) as u8));
            }
        }
        Ok(Self {
            id: *blake3::hash(pixels).as_bytes(),
            size: (width, height),
            tiles,
        })
    }

    fn distance(&self, other: &Self) -> f64 {
        if self.size != other.size {
            return 1.0;
        }
        if self.id == other.id {
            return 0.0;
        }
        // Retain local errors rather than averaging one bad sprite into a
        // whole screen. Include a floor for different pixels with identical tiles.
        let mut peak = 1;
        let mut total = 0u64;
        for (a, b) in self.tiles.iter().zip(&other.tiles) {
            let error = (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
            peak = peak.max(error);
            total += u64::from(error);
        }
        (f64::from(peak) + total as f64 / self.tiles.len() as f64) / 510.0
    }
}

// Stereo level and multiscale difference energy retain spectral changes even
// when a voice disappears under music. No sample-phase lock is required.
#[derive(Default)]
struct Sound {
    samples: usize,
    levels: [[f64; 8]; 2],
}

impl Sound {
    fn new(bytes: &[u8]) -> Self {
        let samples = bytes.as_chunks::<4>().0;
        let mut levels = [[0.0; 8]; 2];
        for (channel, bands) in levels.iter_mut().enumerate() {
            let at = |i: usize| {
                let p = samples[i];
                f64::from(i16::from_le_bytes([p[channel * 2], p[channel * 2 + 1]]))
            };
            for (band, level) in bands.iter_mut().enumerate() {
                let lag = (1 << band) / 2;
                if lag >= samples.len() {
                    break;
                }
                let power = (lag..samples.len())
                    .map(|i| {
                        let d = if lag == 0 {
                            at(i)
                        } else {
                            (at(i) - at(i - lag)) * 0.5
                        };
                        d * d
                    })
                    .sum::<f64>();
                *level = (power / (samples.len() - lag) as f64).sqrt() / 32768.0;
            }
        }
        Self {
            samples: samples.len(),
            levels,
        }
    }

    fn distance(&self, other: &Self) -> f64 {
        let length = self.samples.abs_diff(other.samples) as f64
            / self.samples.max(other.samples).max(1) as f64;
        self.levels
            .as_flattened()
            .iter()
            .zip(other.levels.as_flattened())
            .map(|(a, b)| (a - b).abs())
            .fold(length, f64::max)
    }
}

#[derive(Default)]
pub(super) struct Run {
    pictures: Vec<Arc<Picture>>,
    sounds: Vec<Sound>,
    hashes: Vec<[[u8; 32]; 2]>,
    previous: Arc<Picture>,
    updates: usize,
    update_counts: Vec<usize>,
    pub ns: u64,
}

impl Run {
    pub fn start(screen: &[u8]) -> Result<Self, &'static str> {
        Ok(Self {
            previous: Arc::new(Picture::new(screen)?),
            ..Self::default()
        })
    }

    pub fn push(
        &mut self,
        video: &[u8],
        audio: &[u8],
        hashes: [[u8; 32]; 2],
        ns: u64,
    ) -> Result<(), &'static str> {
        if !video.is_empty() {
            let next = Picture::new(video)?;
            if self.previous.id != next.id || self.previous.size != next.size {
                self.updates += 1;
                self.previous = Arc::new(next);
            }
        }
        self.update_counts.push(self.updates);
        self.pictures.push(self.previous.clone());
        self.sounds.push(Sound::new(audio));
        self.hashes.push(hashes);
        self.ns += ns;
        Ok(())
    }
}

#[derive(Serialize)]
struct Peak {
    error: f64,
    frame: u64,
}

// Banded dynamic time warping. Every frame in both streams participates;
// diagonal wins ties. Collapse repeated matches onto their worst error.
fn align(n: usize, slip: usize, first: u64, distance: impl Fn(usize, usize) -> f64) -> Peak {
    let width = slip * 2 + 1;
    let mut path = vec![(0u8, 0.0); n * width];
    let mut prev = vec![f64::INFINITY; width + 2];
    prev[slip + 1] = 0.0;
    for i in 0..n {
        let mut row = vec![f64::INFINITY; width + 2];
        for j in i.saturating_sub(slip)..=(i + slip).min(n - 1) {
            let k = j + slip - i;
            let error = distance(i, j);
            let (dir, best) = [prev[k + 1], prev[k + 2], row[k]]
                .into_iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            path[i * width + k] = (dir as u8, error);
            row[k + 1] = best + error;
        }
        prev = row;
    }
    let (mut i, mut j) = (n - 1, n - 1);
    let mut errors = vec![0.0_f64; n];
    loop {
        let (dir, error) = path[i * width + j + slip - i];
        errors[i] = errors[i].max(error);
        if (i, j) == (0, 0) {
            break;
        }
        if dir != 2 {
            i -= 1;
        }
        if dir != 1 {
            j -= 1;
        }
    }
    let mut peak = Peak {
        error: 0.0,
        frame: first,
    };
    for (start, stretch) in errors.windows(n.min(STRETCH)).enumerate() {
        let error = stretch.iter().sum::<f64>() / stretch.len() as f64;
        if error > peak.error {
            let offset = stretch
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            peak = Peak {
                error,
                frame: first + (start + offset) as u64,
            };
        }
    }
    peak
}

#[derive(Serialize)]
struct Metric {
    nearest: usize,
    #[serde(flatten)]
    peak: Peak,
    limit: f64,
}

#[derive(Serialize)]
pub(super) struct Score {
    video: Metric,
    audio: Metric,
    pub hash_matches: Vec<usize>,
    updates: usize,
    update_range: [usize; 2],
    pub frame: u64,
    pub excess: f64,
}

pub(super) fn score(candidate: &Run, exact: &[Run], slip: usize, first: u64) -> Score {
    let n = candidate.pictures.len();
    let metric = |video| {
        let nearest = |run: &Run, omit: Option<usize>| {
            exact
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != omit)
                .map(|(index, other)| {
                    let peak = align(n, slip, first, |i, j| {
                        if video {
                            run.pictures[i].distance(&other.pictures[j])
                        } else {
                            run.sounds[i].distance(&other.sounds[j])
                        }
                    });
                    (index, peak)
                })
                .min_by(|a, b| a.1.error.total_cmp(&b.1.error))
                .unwrap()
        };
        let limit = exact
            .iter()
            .enumerate()
            .map(|(i, run)| nearest(run, Some(i)).1.error)
            .fold(0.0, f64::max);
        let (nearest, peak) = nearest(candidate, None);
        Metric {
            nearest,
            peak,
            limit,
        }
    };
    let video = metric(true);
    let audio = metric(false);
    let low = exact.iter().map(|r| r.updates).min().unwrap();
    let high = exact.iter().map(|r| r.updates).max().unwrap();
    let updates = candidate.updates;
    let mut excess = updates.abs_diff(updates.clamp(low, high)) as f64 / n as f64;
    let mut frame = first;
    if excess > 0.0 {
        // Localize a count failure to the start of the final sustained gap.
        // A transient lead or lag inside the window is not itself a fault.
        for i in (0..n).rev() {
            let count = candidate.update_counts[i];
            if exact.iter().any(|run| {
                if updates < low {
                    count >= run.update_counts[i]
                } else {
                    count <= run.update_counts[i]
                }
            }) {
                break;
            }
            frame = first + i as u64;
        }
    }
    for channel in [&video, &audio] {
        let delta = channel.peak.error - channel.limit;
        if delta > excess {
            excess = delta;
            frame = channel.peak.frame;
        }
    }
    // Alignment can hide a shift or select different controls for each channel.
    let hash_matches = exact
        .iter()
        .enumerate()
        .filter_map(|(index, run)| (run.hashes == candidate.hashes).then_some(index))
        .collect();
    Score {
        hash_matches,
        video,
        audio,
        updates,
        update_range: [low, high],
        frame,
        excess,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_malformed_worker_screens_before_scoring() {
        assert!(Run::start(&[0; 11]).is_err());
        let mut run = Run::start(&[]).unwrap();
        for dimensions in [[0u32, 0], [1, 2], [u32::MAX, u32::MAX]] {
            let [width, height] = dimensions;
            let frame = [width, height, 1, 0].map(u32::to_le_bytes);
            assert!(
                run.push(frame.as_flattened(), &[], [[0; 32]; 2], 0)
                    .is_err()
            );
        }
        assert!(run.pictures.is_empty());
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        MissingVoice,
        Texture,
        Drops,
    }

    fn replay(onset: usize, fault: Fault) -> Run {
        replay_channels(onset, onset, fault)
    }

    fn replay_channels(onset: usize, audio_onset: usize, fault: Fault) -> Run {
        let mut run = Run::default();
        for frame in 0..24 {
            let active = (onset..onset + 10).contains(&frame);
            let mut screen = [64u32, 48, 1].map(u32::to_le_bytes).as_flattened().to_vec();
            for y in 0..48 {
                for x in 0..64 {
                    let mut value = if active {
                        128 + (frame - onset) as u8
                    } else {
                        16
                    };
                    // One 8x8 texture in one frame, same average as the original.
                    if frame == 12
                        && fault == Fault::Texture
                        && (16..24).contains(&x)
                        && (8..16).contains(&y)
                    {
                        value = if (x + y) % 2 == 0 {
                            value - 96
                        } else {
                            value + 96
                        };
                    }
                    screen.extend([value, value, value, 255]);
                }
            }
            let mut audio = Vec::new();
            for sample in 0..256 {
                let music: i16 = if sample % 32 < 16 { 6000 } else { -6000 };
                let voice = if (audio_onset..audio_onset + 10).contains(&frame)
                    && fault != Fault::MissingVoice
                {
                    if sample % 4 < 2 { 2000 } else { -2000 }
                } else {
                    0
                };
                audio.extend(music.to_le_bytes());
                audio.extend((music + voice).to_le_bytes());
            }
            if fault == Fault::Drops && active && frame % 2 == 0 {
                screen.clear();
            }
            let hashes = [&screen, &audio].map(|bytes| *blake3::hash(bytes).as_bytes());
            run.push(&screen, &audio, hashes, 1).unwrap();
        }
        run
    }

    #[test]
    fn hash_matches_require_both_channels_from_one_run_without_alignment() {
        let exact = [5, 6, 7, 6].map(|start| replay(start, Fault::None));
        let matches = |candidate: Run, slip| {
            let result = score(&candidate, &exact, slip, 101);
            assert_eq!(result.video.peak.error, 0.0);
            assert_eq!(result.audio.peak.error, 0.0);
            assert_eq!(result.excess, 0.0);
            result.hash_matches
        };
        assert_eq!(matches(replay(6, Fault::None), 2), [1, 3]);
        assert!(matches(replay(8, Fault::None), 2).is_empty());
        assert!(matches(replay_channels(5, 7, Fault::None), 0).is_empty());
    }

    #[test]
    fn ordered_alignment_accepts_an_unseen_slip_but_not_an_unbounded_one() {
        let exact = [5, 6, 7].map(|start| replay(start, Fault::None));
        for start in 5..=8 {
            let result = score(&replay(start, Fault::None), &exact, 2, 101);
            assert_eq!(result.excess, 0.0);
            assert_eq!(result.video.limit, 0.0);
            assert_eq!(result.audio.limit, 0.0);
        }
        assert!(score(&replay(11, Fault::None), &exact, 2, 101).excess > 0.0);
        assert!(align(3, 0, 1, |i, j| if [0, 2, 1][i] == j { 0.0 } else { 1.0 }).error > 0.0);
    }

    #[test]
    fn a_missing_voice_dropped_updates_and_one_bad_texture_are_outside_controls() {
        let exact = [5, 6, 7].map(|start| replay(start, Fault::None));
        let planted = |fault| score(&replay(6, fault), &exact, 2, 101);
        let voice = planted(Fault::MissingVoice);
        assert!(voice.audio.peak.error > voice.audio.limit);
        assert_eq!(voice.video.peak.error, 0.0);
        let drops = planted(Fault::Drops);
        assert!(drops.updates < drops.update_range[0]);
        assert!(drops.excess > 0.0);
        assert!(drops.frame > 101);
        let texture = planted(Fault::Texture);
        assert!(texture.video.peak.error > texture.video.limit);
        assert_eq!(texture.frame, 113);
        assert_eq!(texture.updates, texture.update_range[0]);
    }

    #[test]
    fn skips_duplicates_and_repacked_presentations_are_not_updates() {
        let mut screen = [1u32, 1, 1, 0xff00_0000]
            .map(u32::to_le_bytes)
            .as_flattened()
            .to_vec();
        let mut run = Run::start(&screen).unwrap();
        run.push(&[], &[], [[0; 32]; 2], 0).unwrap();
        screen[8] = 2;
        run.push(&screen, &[], [[0; 32]; 2], 0).unwrap();
        assert_eq!(run.updates, 0);
        screen[12] = 1;
        run.push(&screen, &[], [[0; 32]; 2], 0).unwrap();
        assert_eq!(run.updates, 1);
    }
}
