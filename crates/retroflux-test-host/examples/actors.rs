//! One synthetic instruction per refresh toggles a divider. An independent
//! sampler updates a different byte during the instruction.
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, Location, ObservedEmulator, Step,
};
use retroflux_test_host::conformance::{Channel, Checks, Frame};
use retroflux_trace::{
    execution::{Action, Outcome},
    timeline::{Event, Header, Record, SCHEMA, Sink, Writer},
};

struct Board([u8; 2]);
struct Monitor<S> {
    frame: u32,
    sink: S,
}

impl Board {
    fn step(
        &mut self,
        frame: &mut FrameContext<'_>,
        mut emit: impl FnMut(u64, &dyn Fn() -> Event) -> std::io::Result<()>,
        activity: u64,
    ) -> Result<Step, CoreError> {
        // Both actors do one operation per refresh, so the frame number
        // supplies a unique sequence for each. Ticks below are master offsets.
        let cpu = |action| Event::Execution {
            component: "cpu".into(),
            activity,
            action,
        };
        emit(0, &|| {
            cpu(Action::Begin {
                space: "code".into(),
                pc: 0,
            })
        })?;
        let before = self.0[0];
        let value = before ^ 1;
        emit(1, &|| {
            cpu(Action::Write {
                space: "data".into(),
                address: 12,
                value,
                outcome: Outcome::Accepted,
            })
        })?;
        self.0[0] = value;
        emit(1, &|| cpu(mutation(0, before, value)))?;
        let hz = if value == 1 { 120 } else { 60 };
        emit(1, &|| Event::Rate {
            component: "sampler".into(),
            hz_numerator: hz,
            hz_denominator: 1,
        })?;
        let previous = self.0[1];
        self.0[1] = previous.wrapping_add((hz / 60) as u8);
        emit(2, &|| Event::Execution {
            component: "sampler".into(),
            activity,
            action: mutation(1, previous, self.0[1]),
        })?;
        emit(3, &|| {
            cpu(Action::Retire {
                bytes: Some(vec![0x21, 12]),
            })
        })?;
        frame.present_rgb565(&[u16::from(self.0[1])], 1, 1, 1)?;
        Ok(Step::Continue)
    }
}
fn mutation(offset: u64, before: u8, after: u8) -> Action {
    Action::Mutation {
        location: Location {
            region: "system",
            offset,
        }
        .into(),
        before,
        after,
    }
}
impl Emulator for Board {
    const INFO: CoreInfo = CoreInfo {
        name: "Actors",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self([0; 2]))
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        self.0 = [0; 2];
        Ok(())
    }
    fn system_ram(&self) -> &[u8] {
        &self.0
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.step(frame, |_, _| Ok(()), 0)
    }
}
impl<S: Sink> ObservedEmulator<Monitor<S>> for Board {
    fn run_observed(
        &mut self,
        host: &mut FrameContext<'_>,
        monitor: &mut Monitor<S>,
    ) -> Result<Step, CoreError> {
        monitor.frame = monitor.frame.checked_add(1).ok_or("frame overflow")?;
        let frame = monitor.frame;
        self.step(
            host,
            |offset, event| {
                monitor.sink.observe(&Record {
                    frame,
                    ticks: 4 * u64::from(frame - 1) + offset,
                    event: event(),
                })
            },
            u64::from(frame),
        )
    }
}
fn capture() -> Result<Vec<u8>, CoreError> {
    let sink = Writer::new(
        Vec::new(),
        &Header {
            schema: SCHEMA.into(),
            domain: "actors-v1-neutral".into(),
            stream: "actors-execution-v1".into(),
            clock: "master-240hz".into(),
            request_id: "example".into(),
            count: 12,
        },
    )?;
    let mut monitor = Monitor { frame: 0, sink };
    Checks::<Board>::new(Content::None, &[Frame::default(); 2])
        .memory(&[Channel::System])
        .observed(&mut monitor)?;
    Ok(monitor.sink.finish()?)
}
fn main() -> Result<(), CoreError> {
    use std::io::Write;
    Ok(std::io::stdout().lock().write_all(&capture()?)?)
}
#[test]
fn correlations_follow_the_actor_not_the_nearest_fetch() -> Result<(), CoreError> {
    use retroflux_trace::timeline::Reader;
    let bytes = capture()?;
    let records = Reader::new(bytes.as_slice())?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(records.len(), 12);
    for (index, group) in records.chunks_exact(6).enumerate() {
        for i in [0, 1, 2, 4, 5] {
            let Event::Execution {
                component,
                activity,
                ..
            } = &group[i].event
            else {
                panic!("missing execution record")
            };
            assert_eq!(*activity, index as u64 + 1);
            assert_eq!(component, if i == 4 { "sampler" } else { "cpu" });
        }
        assert!(
            matches!(group[3].event,Event::Rate{hz_numerator,..} if hz_numerator==[120,60][index])
        );
        assert!(
            matches!(group[4].event,Event::Execution{action:Action::Mutation{after,..},..} if after==[2,3][index])
        );
    }
    Ok(())
}
