//! In-memory host sinks shared by native comparison and Lab workers.
use retroflux_core::{AudioSink, AvInfo, AvSink, Host, InputSource, StereoSample};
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
    current: Option<Vec<u8>>,
    frame_seconds: f64,
    configurations: usize,
}

impl AvSink for Mode {
    fn configure(&mut self, info: AvInfo) -> bool {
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
