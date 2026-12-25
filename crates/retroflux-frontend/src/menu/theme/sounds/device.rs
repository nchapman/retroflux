use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

use super::{wav::Clip, worker::Sink};

pub(super) struct Output {
    _stream: Stream,
    voice: Arc<Mutex<Option<Voice>>>,
}

impl Sink for Output {
    fn restart(&mut self, clip: Arc<Clip>) {
        if let Ok(mut voice) = self.voice.lock() {
            *voice = Some(Voice { clip, position: 0. });
        }
    }
}

pub(super) fn open(stopped: &Arc<AtomicBool>) -> Option<Output> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    // Match retroflux-audio's fast path: skip ALSA's full format probe.
    #[cfg(target_os = "linux")]
    if host.id() == cpal::HostId::Alsa
        && let Some(output) = start::<f32>(
            &device,
            stopped,
            StreamConfig {
                channels: 2,
                sample_rate: 48_000,
                buffer_size: cpal::BufferSize::Default,
            },
        )
    {
        return Some(output);
    }
    if stopped.load(Ordering::Acquire) {
        return None;
    }
    let config = device.default_output_config().ok()?;
    match config.sample_format() {
        SampleFormat::F32 => start::<f32>(&device, stopped, config.config()),
        SampleFormat::F64 => start::<f64>(&device, stopped, config.config()),
        SampleFormat::I16 => start::<i16>(&device, stopped, config.config()),
        SampleFormat::U16 => start::<u16>(&device, stopped, config.config()),
        SampleFormat::I24 => start::<cpal::I24>(&device, stopped, config.config()),
        SampleFormat::I32 => start::<i32>(&device, stopped, config.config()),
        _ => None,
    }
}

fn start<T: SizedSample + FromSample<f32>>(
    device: &Device,
    stopped: &Arc<AtomicBool>,
    config: StreamConfig,
) -> Option<Output> {
    if stopped.load(Ordering::Acquire) {
        return None;
    }
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    if channels == 0 || rate == 0 {
        return None;
    }
    let voice = Arc::new(Mutex::new(None::<Voice>));
    let audio = voice.clone();
    let cancel = stopped.clone();
    let stream = device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                output.fill(T::EQUILIBRIUM);
                // Never wait for a restart or free even a finished clip on the callback.
                if !cancel.load(Ordering::Acquire)
                    && let Ok(mut guard) = audio.try_lock()
                    && let Some(voice) = guard.as_mut()
                {
                    voice.render(output, channels, rate);
                }
            },
            |_| {},
            None,
        )
        .ok()?;
    if stopped.load(Ordering::Acquire) {
        return None;
    }
    stream.play().ok()?;
    Some(Output {
        _stream: stream,
        voice,
    })
}

struct Voice {
    clip: Arc<Clip>,
    position: f64,
}

impl Voice {
    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        channels: usize,
        rate: u32,
    ) {
        let step = f64::from(self.clip.rate) / f64::from(rate);
        let frames = &self.clip.frames;
        for frame in out.chunks_exact_mut(channels) {
            let i = self.position as usize;
            let Some(a) = frames.get(i) else { break };
            let b = frames.get(i + 1).unwrap_or(a);
            let t = self.position.fract() as f32;
            let [left, right] = [0, 1].map(|c| a[c] + (b[c] - a[c]) * t);
            let convert = |x: f32| T::from_sample(x.clamp(-1., 1.0f32.next_down()));
            if channels == 1 {
                frame[0] = convert((left + right) * 0.5);
            } else {
                frame[0] = convert(left);
                frame[1] = convert(right);
            }
            self.position += step;
        }
    }
}

#[test]
fn interpolation_continues_across_callbacks_and_ends_in_silence() {
    let mut voice = Voice {
        clip: Arc::new(Clip {
            rate: 24000,
            frames: vec![[-1., 0.], [0., 0.5]],
        }),
        position: 0.,
    };
    let mut stereo = [0f32; 4];
    voice.render(&mut stereo, 2, 48000);
    assert_eq!(stereo, [-1., 0., -0.5, 0.25]);
    let mut mono = [0i16; 3];
    voice.render(&mut mono, 1, 48000);
    assert_eq!(mono, [8192, 8192, 0]);
}
