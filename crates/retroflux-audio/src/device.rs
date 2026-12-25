#[cfg(feature = "device")]
use std::sync::atomic::Ordering;

#[cfg(feature = "device")]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(feature = "device")]
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use retroflux_core::StereoSample;

use super::queue::{Reader, Stats, Writer, queue};
use super::resample::Converter;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The stream owns only the reader. All DSP and stream management run on the host thread.
pub struct Output {
    #[cfg(feature = "device")]
    stream: Option<Stream>,
    transport: Option<Box<dyn Send>>,
    writer: Writer,
    converter: Converter,
    input_rate: f64,
}

impl Output {
    /// Use the system default or an exact CPAL device ID. Never change the
    /// device's sample rate to follow a core.
    #[cfg(feature = "device")]
    pub fn open(id: Option<&str>, input_rate: f64, latency_ms: u32, volume: u8) -> Result<Self> {
        open_output_device(id, |device, config, format| {
            Self::start(device, config, format, input_rate, latency_ms, volume)
        })
    }

    #[cfg(feature = "device")]
    fn start(
        device: &Device,
        config: StreamConfig,
        format: SampleFormat,
        input_rate: f64,
        latency_ms: u32,
        volume: u8,
    ) -> Result<Self> {
        if config.channels == 0 {
            return Err("output has no channels".into());
        }
        let (mut output, reader) = Self::pair(input_rate, config.sample_rate, latency_ms, volume)?;
        let stream = match format {
            SampleFormat::F32 => build::<f32>(device, config, reader),
            SampleFormat::F64 => build::<f64>(device, config, reader),
            SampleFormat::I16 => build::<i16>(device, config, reader),
            SampleFormat::U16 => build::<u16>(device, config, reader),
            SampleFormat::I32 => build::<i32>(device, config, reader),
            SampleFormat::I24 => build::<cpal::I24>(device, config, reader),
            other => return Err(format!("unsupported output format {other}").into()),
        }?;
        stream.play()?;
        output.stream = Some(stream);
        Ok(output)
    }

    /// Start a host's negotiated S16 stereo stream. The returned guard must
    /// stop callbacks and release the reader on drop. Menu pause keeps it live.
    pub fn custom<G: Send + 'static>(
        input_rate: f64,
        rate: u32,
        latency_ms: u32,
        volume: u8,
        callback_frames: usize,
        start: impl FnOnce(crate::StereoReader) -> G,
    ) -> Result<Self> {
        let (mut output, reader) = Self::pair(input_rate, rate, latency_ms, volume)?;
        if !(1..=output.stats().capacity / 2).contains(&callback_frames) {
            return Err("unsupported output callback size".into());
        }
        output.transport = Some(Box::new(start(crate::StereoReader(reader))));
        Ok(output)
    }

    /// Drive the real stereo callback with a synthetic device clock.
    #[cfg(any(test, feature = "simulation"))]
    pub fn simulated(
        input_rate: f64,
        rate: u32,
        latency_ms: u32,
    ) -> Result<(Self, impl FnMut(&mut [f32]))> {
        let (output, mut reader) = Self::pair(input_rate, rate, latency_ms, 100)?;
        Ok((output, move |samples: &mut [f32]| reader.render(samples, 2)))
    }

    fn pair(input_rate: f64, rate: u32, latency_ms: u32, volume: u8) -> Result<(Self, Reader)> {
        if !(16..=128).contains(&latency_ms) || volume > 100 {
            return Err("expected 16–128 ms latency and 0–100% volume".into());
        }
        let converter = Converter::new(input_rate, rate)?;
        let (writer, reader) = queue(rate, latency_ms, f32::from(volume) / 100.0);
        Ok((
            Self {
                #[cfg(feature = "device")]
                stream: None,
                transport: None,
                writer,
                converter,
                input_rate,
            },
            reader,
        ))
    }

    pub fn stats(&self) -> Stats {
        self.writer.stats()
    }

    /// Preserve bursts while the host gates production at `Stats::high_water`.
    /// Turn this off when the wait expires to resume stale-backlog trimming.
    /// The queue is still bounded and writes never block.
    pub fn set_paced(&mut self, paced: bool) {
        self.writer.set_paced(paced);
    }

    /// A failed stream cannot make progress while the producer waits.
    pub fn failed(&self) -> bool {
        self.writer.failed()
    }

    /// Apply feedback once per emulation step. Positive correction produces more audio.
    pub fn prepare(&mut self, fps: f64, correction: f64) -> Result<()> {
        if self.writer.failed() {
            return Err("output stream failed or requested an oversized buffer".into());
        }
        self.writer
            .set_period((f64::from(self.stats().rate) / fps).ceil() as usize);
        self.converter.set_correction(correction)?;
        Ok(())
    }

    pub fn write(&mut self, input_rate: f64, samples: &[StereoSample]) -> Result<()> {
        if self.input_rate != input_rate {
            // Old queued frames are already at device rate. Only the incomplete
            // input chunk and filter history belong to the old mode.
            self.converter = Converter::new(input_rate, self.stats().rate)?;
            self.input_rate = input_rate;
        }
        self.converter
            .write(samples, |frames| self.writer.write(frames))?;
        Ok(())
    }

    pub(super) fn close(mut self) {
        use std::time::{Duration, Instant};

        self.writer.flush(true);
        let deadline = Instant::now() + Duration::from_millis(20);
        while self.writer.rendering() && !self.failed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn reset(&mut self) {
        self.reset_queue(false);
    }

    pub(super) fn reset_queue(&mut self, fade: bool) {
        self.writer.flush(fade);
        self.converter.reset();
    }
}

/// Open the requested device and negotiate its format. The callback may
/// be retried with the driver's preferred format after a CPAL stream error.
#[cfg(feature = "device")]
pub fn open_output_device<T>(
    id: Option<&str>,
    mut start: impl FnMut(&Device, StreamConfig, SampleFormat) -> Result<T>,
) -> Result<T> {
    let host = cpal::default_host();
    let device = match id {
        Some(id) => host
            .device_by_id(&id.parse()?)
            .ok_or("unknown output device")?,
        None => host
            .default_output_device()
            .ok_or("no default output device")?,
    };
    #[cfg(target_os = "linux")]
    let default_alsa = id.is_none() && host.id() == cpal::HostId::Alsa;
    #[cfg(not(target_os = "linux"))]
    let default_alsa = false;
    negotiate(
        default_alsa,
        || device.default_output_config(),
        |config, format| start(&device, config, format),
    )
}

#[cfg(feature = "device")]
pub fn output_devices() -> Result<Vec<(String, String)>> {
    // An output can disappear during enumeration. Keep the selectable IDs
    // even when the driver cannot provide a friendly name.
    let devices = cpal::default_host().output_devices()?;
    Ok(devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device
                .description()
                .map(|info| info.name().to_owned())
                .unwrap_or_default();
            Some((id, name))
        })
        .collect())
}

#[cfg(test)]
mod tests;

#[cfg(feature = "device")]
fn negotiate<T>(
    default_alsa: bool,
    discover: impl FnOnce() -> std::result::Result<cpal::SupportedStreamConfig, cpal::Error>,
    mut start: impl FnMut(StreamConfig, SampleFormat) -> Result<T>,
) -> Result<T> {
    // CPAL's ALSA backend probes hundreds of format/channel combinations to
    // rank this format first. Let the default PCM accept or reject it directly.
    if default_alsa {
        let stereo = StreamConfig {
            channels: 2,
            sample_rate: 48_000,
            buffer_size: cpal::BufferSize::Default,
        };
        match start(stereo, SampleFormat::F32) {
            // Retry stream failures, not invalid Retroflux settings.
            Err(error) if error.is::<cpal::Error>() => (),
            result => return result,
        }
    }
    let supported = discover()?;
    start(supported.config(), supported.sample_format())
}

#[cfg(feature = "device")]
fn build<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    mut reader: Reader,
) -> Result<Stream> {
    let channels = usize::from(config.channels);
    let shared = reader.shared.clone();
    Ok(device.build_output_stream(
        config,
        move |output: &mut [T], _| reader.render(output, channels),
        move |error| stream_event(&shared, error.kind()),
        None,
    )?)
}

#[cfg(feature = "device")]
fn stream_event(shared: &super::queue::Shared, kind: cpal::ErrorKind) {
    use cpal::ErrorKind;
    match kind {
        // CPAL keeps the stream active after an automatic reroute or a denied
        // priority boost. A lost or invalidated stream is a different event.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
        ErrorKind::Xrun => {
            shared.xruns.fetch_add(1, Ordering::Relaxed);
        }
        _ => shared.failed.store(true, Ordering::Relaxed),
    }
}
