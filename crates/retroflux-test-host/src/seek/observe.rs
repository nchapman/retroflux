use std::cell::RefCell;

use blake3::Hasher;
use retroflux_core::{
    AudioSink, AvInfo, AvSink, Host, PixelFormat, StereoSample, VideoFrame, VideoSink,
};
use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, Emulator, MemoryMap, NativeSession, RamView, Region};

// The three sinks share one ordered transcript. No device, notifications,
// repeat frames or other host state survives a step.
#[derive(Default)]
pub(super) struct Transcript(RefCell<Hasher>);

struct Sink<'a>(&'a RefCell<Hasher>);

impl Transcript {
    pub fn with_host<T>(&self, mut input: Frame, run: impl FnOnce(&mut Host<'_>) -> T) -> T {
        run(&mut Host {
            input: &mut input,
            video: &mut Sink(&self.0),
            audio: &mut Sink(&self.0),
            av: &mut Sink(&self.0),
        })
    }

    pub fn digest(self) -> [u8; 32] {
        *self.0.into_inner().finalize().as_bytes()
    }
}

fn mode(hash: &mut Hasher, info: AvInfo) {
    hash.update(&info.geometry.width.to_le_bytes());
    hash.update(&info.geometry.height.to_le_bytes());
    // A present aspect ratio must be positive.
    hash.update(&info.geometry.aspect_ratio.unwrap_or_default().to_le_bytes());
    hash.update(&info.frames_per_second.to_le_bytes());
    hash.update(&info.sample_rate_hz.to_le_bytes());
}

fn bytes(hash: &mut Hasher, data: &[u8]) {
    hash.update(&data.len().to_le_bytes());
    hash.update(data);
}

impl VideoSink for Sink<'_> {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        let mut hash = self.0.borrow_mut();
        hash.update(b"V");
        hash.update(&[match frame.format {
            PixelFormat::Xrgb1555 => 0,
            PixelFormat::Rgb565 => 1,
            PixelFormat::Xrgb8888 => 2,
        }]);
        hash.update(&frame.width.to_le_bytes());
        hash.update(&frame.height.to_le_bytes());
        hash.update(&frame.pitch.to_le_bytes());
        bytes(&mut hash, frame.data);
    }
}

impl AudioSink for Sink<'_> {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        let mut hash = self.0.borrow_mut();
        hash.update(b"A");
        hash.update(&samples.len().to_le_bytes());
        for sample in samples {
            hash.update(&sample.left.to_le_bytes());
            hash.update(&sample.right.to_le_bytes());
        }
        samples.len()
    }
}

impl AvSink for Sink<'_> {
    fn configure(&mut self, info: AvInfo) -> bool {
        let mut hash = self.0.borrow_mut();
        hash.update(b"C");
        mode(&mut hash, info);
        true
    }

    fn message(&mut self, text: &str, frames: u32) -> bool {
        let mut hash = self.0.borrow_mut();
        hash.update(b"M");
        hash.update(&frames.to_le_bytes());
        bytes(&mut hash, text.as_bytes());
        false
    }
}

pub(super) fn machine<E: Emulator>(
    session: &NativeSession<E>,
    map: &MemoryMap,
) -> Result<[u8; 32], CoreError> {
    let memory = map.view(session)?;
    let mut hash = Hasher::new();
    mode(&mut hash, session.av_info());
    hash.update(&[
        u8::from(session.region() == Region::Pal),
        u8::from(session.is_shutdown()),
    ]);
    let mut buffer = [0; 4096];
    for ram in [
        memory.system_ram(),
        memory.video_ram(),
        RamView::Live(session.battery()),
        RamView::Live(session.rtc()),
    ] {
        let cells = match ram {
            RamView::Borrowed(data) => {
                bytes(&mut hash, data);
                continue;
            }
            RamView::Live(cells) => cells,
        };
        hash.update(&cells.len().to_le_bytes());
        for chunk in cells.chunks(buffer.len()) {
            for (byte, cell) in buffer.iter_mut().zip(chunk) {
                *byte = cell.get();
            }
            hash.update(&buffer[..chunk.len()]);
        }
    }
    Ok(*hash.finalize().as_bytes())
}
