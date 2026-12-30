//! In-memory host sinks shared by native comparison and Lab workers.
use retroflux_core::{AudioSink, AvInfo, AvSink, Host, InputSource, StereoSample};
use retroflux_sdk::VideoGeometry;
use retroflux_video::SoftwareVideo;

#[derive(Clone, Default)]
struct Audio {
    bytes: Vec<u8>,
    overflow: bool,
}

impl AudioSink for Audio {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        if samples.len() > (16 * 1024 * 1024 - self.bytes.len()) / 4 {
            self.overflow = true;
            return 0;
        }
        self.bytes.reserve(samples.len() * 4);
        for sample in samples {
            let [l0, l1] = sample.left.to_le_bytes();
            let [r0, r1] = sample.right.to_le_bytes();
            self.bytes.extend_from_slice(&[l0, l1, r0, r1]);
        }
        samples.len()
    }
}

#[derive(Clone, Default)]
struct Mode {
    export_geometry: Option<VideoGeometry>,
    current: Option<Vec<u8>>,
    frame_seconds: f64,
    configurations: usize,
}

impl AvSink for Mode {
    fn configure(&mut self, info: AvInfo) -> bool {
        let info = match self.export_geometry {
            Some(geometry) if !geometry.accepts(info) => return false,
            Some(geometry) => geometry.nominal(info),
            None => info,
        };
        self.current = Some(format!("{info:?}").into_bytes());
        self.frame_seconds = info.frames_per_second.recip();
        self.configurations += 1;
        true
    }
}

/// Retains the current AV mode and visible image between steps.
#[derive(Clone, Default)]
pub struct Capture {
    audio: Audio,
    av: Mode,
    video: SoftwareVideo,
    presentations: usize,
    image: Vec<u8>,
}

/// Normalized observations borrowed until the next host call.
pub struct Output<'a> {
    /// Empty on a skipped step, otherwise the current screen.
    pub video: &'a [u8],
    /// Little-endian width, height, presentation count and packed RGBA8.
    pub screen: &'a [u8],
    /// Interleaved signed little-endian stereo samples.
    pub audio: &'a [u8],
    pub av: Option<&'a [u8]>,
    /// Total AV configurations received, including the initial mode.
    pub configurations: usize,
}

impl Capture {
    // Project only native metadata. Keep the actual video, and all observations
    // of the compiled export, independent of the expected viewport.
    pub(crate) fn for_export(geometry: VideoGeometry) -> Self {
        let mut capture = Self::default();
        capture.av.export_geometry = Some(geometry);
        capture
    }

    pub(crate) fn initial_mode(&mut self, mode: AvInfo) -> bool {
        mode.is_valid() && self.av.configure(mode)
    }

    pub fn host<'a>(&'a mut self, input: &'a mut dyn InputSource) -> Host<'a> {
        Host {
            input,
            audio: &mut self.audio,
            video: &mut self.video,
            av: &mut self.av,
        }
    }

    /// Duration of the next step in emulated seconds, or zero before configuration.
    pub fn frame_seconds(&self) -> f64 {
        self.av.frame_seconds
    }

    /// Start a new step, discarding the previous audio batch.
    pub fn begin(&mut self) {
        self.audio.bytes.clear();
    }

    /// Consume pending presentations once per boundary, including load.
    pub fn finish(&mut self) -> Result<Output<'_>, &'static str> {
        if self.audio.overflow {
            return Err("audio exceeds 16 MiB in one step");
        }
        let count = self.video.presentations() - self.presentations;
        self.presentations += count;
        // Compare the final visible image, including a repeat of a prior frame,
        // not pitch padding, unused X bits, or the original packing format.
        if let Some((width, height, rgba)) = self.video.take_upload()? {
            self.image.clear();
            self.image.extend(width.to_le_bytes());
            self.image.extend(height.to_le_bytes());
            self.image.extend([0; 4]);
            self.image.extend(rgba);
        }
        if count > 0 {
            self.image[8..12].copy_from_slice(
                &u32::try_from(count)
                    .map_err(|_| "too many presentations")?
                    .to_le_bytes(),
            );
        }
        Ok(Output {
            video: if count > 0 { &self.image } else { &[] },
            screen: &self.image,
            audio: &self.audio.bytes,
            av: self.av.current.as_deref(),
            configurations: self.av.configurations,
        })
    }
}

/// Orient a requested screenshot without changing replay observations or
/// paying for a second image on every comparison step. Preserve the count.
pub fn screenshot(screen: &[u8], turns: u32) -> Result<std::borrow::Cow<'_, [u8]>, &'static str> {
    let rotation = retroflux_video::Rotation::new(turns);
    if screen.is_empty() || rotation.turns() == 0 {
        return Ok(screen.into());
    }
    let (header, rgba) = screen
        .split_first_chunk::<12>()
        .ok_or("short screen header")?;
    let w = u32::from_le_bytes(header[..4].try_into().unwrap());
    let h = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let size = rotation.size((w, h));
    let mut image = Vec::with_capacity(screen.len());
    image.extend(size.0.to_le_bytes());
    image.extend(size.1.to_le_bytes());
    image.extend(&header[8..]);
    rotation
        .append_rgba((w, h), rgba, size, &mut image)
        .ok_or("invalid screen image")?;
    Ok(image.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshots_rotate_without_mutating_replay_pixels() {
        let mut screen = [3u32, 2, 7].map(u32::to_le_bytes).as_flattened().to_vec();
        screen.extend([1u32, 2, 3, 4, 5, 6].map(u32::to_le_bytes).as_flattened());
        for (turns, expected) in [
            [3u32, 2, 7, 1, 2, 3, 4, 5, 6],
            [2, 3, 7, 3, 6, 2, 5, 1, 4],
            [3, 2, 7, 6, 5, 4, 3, 2, 1],
            [2, 3, 7, 4, 1, 5, 2, 6, 3],
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                screenshot(&screen, turns as u32).unwrap().as_ref(),
                expected.map(u32::to_le_bytes).as_flattened()
            );
        }
        assert!(screenshot(&screen[0..13], 1).is_err());
        assert!(screenshot(&[], 3).unwrap().is_empty());
    }
}
