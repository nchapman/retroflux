use retroflux_audio::AudioRecorder;
use retroflux_core::{
    AvInfo, Control, Device, Geometry, Host, PixelFormat, Session, Step, StereoSample, VideoFrame,
};
use retroflux_input::{ScriptedInput, Snapshot};
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_video::FrameRecorder;

const AXIS: Control = Control {
    device: Device::Analog,
    index: 1,
    id: 0,
};
const INITIAL: AvInfo = AvInfo {
    geometry: Geometry {
        width: 1,
        height: 1,
        aspect_ratio: None,
    },
    frames_per_second: 60.0,
    sample_rate_hz: 48_000.0,
};
const UPDATED: AvInfo = AvInfo {
    geometry: Geometry {
        width: 2,
        height: 1,
        aspect_ratio: Some(1.5),
    },
    frames_per_second: 50.0,
    sample_rate_hz: 44_100.0,
};

#[derive(Default)]
struct Recorders {
    video: FrameRecorder,
    audio: AudioRecorder,
    input: ScriptedInput,
    av: AvHistory,
}

impl Recorders {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.av,
        }
    }
}

struct Probe;

impl Session for Probe {
    type Error = &'static str;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, Self::Error> {
        assert!(host.av.configure(INITIAL));
        host.input.poll();
        let value = host.input.state(0, AXIS);
        assert_eq!(
            host.audio.write_samples(&[StereoSample {
                left: value,
                right: 0
            }]),
            1
        );
        assert!(host.av.configure(UPDATED));
        host.video.submit_frame(VideoFrame {
            data: &[1, 2, 3, 4],
            width: 2,
            height: 1,
            pitch: 4,
            format: PixelFormat::Rgb565,
        });
        Ok(Step::Shutdown)
    }
}

#[test]
fn headless_host_routes_input_and_output_and_stops_at_shutdown() {
    let mut recorders = Recorders::default();
    recorders.input.push(Snapshot::from([((0, AXIS), -123)]));

    assert_eq!(
        run_steps(&mut Probe, &mut recorders.host(), 10),
        Ok(Step::Shutdown)
    );
    assert_eq!(
        recorders.audio.samples(),
        &[StereoSample {
            left: -123,
            right: 0
        }]
    );
    assert_eq!(recorders.video.presentations(), 1);
    assert_eq!(recorders.av.changes(), &[INITIAL, UPDATED]);
}

#[test]
fn rejected_rate_does_not_replace_the_active_configuration() {
    let mut recorders = Recorders::default();
    let host = recorders.host();
    assert!(host.av.configure(INITIAL));
    assert!(!host.av.configure(AvInfo {
        sample_rate_hz: f64::NAN,
        ..UPDATED
    }));
    assert_eq!(recorders.av.changes(), &[INITIAL]);
}

struct LimitedSession {
    calls: usize,
}

impl Session for LimitedSession {
    type Error = &'static str;

    fn step(&mut self, _: &mut Host<'_>) -> Result<Step, Self::Error> {
        self.calls += 1;
        match self.calls {
            1..=3 => Ok(Step::Continue),
            4 => Err("step failed"),
            _ => panic!("stepped a failed session"),
        }
    }
}

#[test]
fn respects_zero_and_nonzero_step_budgets() {
    let mut recorders = Recorders::default();
    let mut session = LimitedSession { calls: 0 };
    assert_eq!(
        run_steps(&mut session, &mut recorders.host(), 0),
        Ok(Step::Continue)
    );
    assert_eq!(session.calls, 0);
    assert_eq!(
        run_steps(&mut session, &mut recorders.host(), 3),
        Ok(Step::Continue)
    );
    assert_eq!(session.calls, 3);
}

#[test]
fn errors_stop_execution_immediately() {
    let mut session = LimitedSession { calls: 0 };
    let mut recorders = Recorders::default();
    assert_eq!(
        run_steps(&mut session, &mut recorders.host(), 10),
        Err("step failed")
    );
}
