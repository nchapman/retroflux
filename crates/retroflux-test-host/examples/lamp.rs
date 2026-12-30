//! A pulse divider drives a one-pixel lamp and a battery-backed usage meter.
//! Write a native inspection report after checking replay and observation.
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, Load, LoadConfig,
    LoadContent, ObservedEmulator, Step, inspection::*,
};
use retroflux_test_host::{
    TestHost,
    conformance::{Channel, Checks, Frame, Reset},
};

struct Lamp {
    ticks: u64,
    carry: u64,
}
impl Lamp {
    fn step(
        &mut self,
        frame: &mut FrameContext<'_>,
        observe: impl FnOnce(u64),
    ) -> Result<Step, CoreError> {
        // 150 Hz / 60 Hz gives five half-edges per refresh.
        let halves = self.carry + 5;
        self.ticks = self.ticks.checked_add(halves / 2).ok_or("clock overflow")?;
        self.carry = halves % 2;
        let mut meter = [0; 2];
        frame.copy_save_ram_into(&mut meter)?;
        frame.copy_save_ram_from(&u16::from_le_bytes(meter).wrapping_add(1).to_le_bytes())?;
        observe(self.ticks);
        let pixel = if self.ticks.is_multiple_of(2) {
            0
        } else {
            u16::MAX
        };
        frame.present_rgb565(&[pixel], 1, 1, 1)?;
        Ok(Step::Continue)
    }
}
impl Emulator for Lamp {
    const INFO: CoreInfo = CoreInfo {
        name: "Lamp",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const STATE_BYTES: usize = 24;
    const SAVE_RAM_BYTES: usize = 2;
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self { ticks: 0, carry: 0 })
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
        self.ticks = 0;
        self.carry = 0;
        Ok(())
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.step(frame, |_| {})
    }
    fn serialize(&self, out: &mut [u8]) -> Result<(), CoreError> {
        Ok(retroflux_state::encode(&[self.ticks, self.carry, 2], out)?)
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let [ticks, carry, grid]: [u64; 3] = retroflux_state::decode(bytes)?;
        if grid != 2 || carry >= 2 {
            return Err("fractional tick cannot be represented exactly".into());
        }
        if !(u128::from(ticks) * 2 + u128::from(carry)).is_multiple_of(5) {
            return Err("partial refresh".into());
        }
        self.carry = carry;
        self.ticks = ticks;
        Ok(())
    }
}
impl ObservedEmulator<Vec<u64>> for Lamp {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        trace: &mut Vec<u64>,
    ) -> Result<Step, CoreError> {
        self.step(frame, |n| trace.push(n))
    }
}
impl InspectState for Lamp {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            components: vec![Component {
                name: "lamp".into(),
                clock: Some("oscillator".into()),
                features: vec![Feature::State],
            }],
            clocks: vec![Clock {
                name: "oscillator".into(),
                ticks: self.ticks,
                hz_numerator: 150,
                hz_denominator: 1,
            }],
            inputs: vec![],
        }
    }
    fn inspect(&self, component: &str) -> Result<Sample, CoreError> {
        if component != "lamp" {
            return Err("unknown component".into());
        }
        Ok(Sample::Current {
            fields: vec![Field {
                name: "lit".into(),
                value: Value::Flag(!self.ticks.is_multiple_of(2)),
            }],
        })
    }
}
fn run() -> Result<Report, CoreError> {
    let frames = [Frame::default(); 5];
    let checks = Checks::<Lamp>::new(Content::None, &frames)
        .memory(&[Channel::Save])
        .with_state();
    checks.cold()?;
    // A half-edge at tick zero cannot occur at a refresh boundary. Flip the
    // first byte of the carry and verify rejection leaves the machine intact.
    retroflux_test_host::conformance::rejects_corruption(
        Load::content(Content::None).build::<Lamp>()?,
        |bytes| bytes[8] ^= 1,
    )?;
    checks.restore(3)?;
    checks.reset(3, Reset::KeepPersistence)?;
    let mut trace = Vec::new();
    checks.observed(&mut trace)?;
    assert_eq!(trace, [2, 5, 7, 10, 12]);
    let mut host = TestHost::<Lamp>::load(Content::None)?;
    host.run_frames(frames.len())?;
    // Only this fixed fixture has one build contract, no content/options,
    // zero initial storage and an entirely neutral input route. Real ports
    // should derive a domain from all of those inputs, not just a core name.
    host.session()
        .inspection("lamp-v1-neutral", frames.len() as u64, &["lamp"])
}
fn main() -> Result<(), CoreError> {
    serde_json::to_writer(std::io::stdout().lock(), &run()?)?;
    Ok(())
}
#[test]
fn replay_and_inspect() {
    assert_eq!(run().unwrap().capabilities.clocks[0].ticks, 12);
}

#[test]
fn snapshot_keeps_the_half_edge_and_rejects_invalid_phases() -> Result<(), CoreError> {
    let mut host = TestHost::<Lamp>::load(Content::None)?;
    host.run_frames(1)?;
    let mut snapshot = [0; Lamp::STATE_BYTES];
    host.session().serialize(&mut snapshot)?;
    assert_eq!(retroflux_state::decode::<[u64; 3]>(&snapshot)?, [2, 1, 2]);

    let mut lamp = Load::content(Content::None).build::<Lamp>()?;
    lamp.unserialize(&snapshot)?;
    for invalid in [[0_u64, 0, 3], [4, 2, 2], [0, 1, 2]] {
        let mut bytes = [0; Lamp::STATE_BYTES];
        retroflux_state::encode(&invalid, &mut bytes)?;
        assert!(lamp.unserialize(&bytes).is_err());
        lamp.serialize(&mut bytes)?;
        assert_eq!(bytes, snapshot);
    }
    Ok(())
}

#[test]
fn last_complete_refresh_rejects_tick_overflow() -> Result<(), CoreError> {
    let mut host = TestHost::<Lamp>::load(Content::None)?;
    let mut bytes = [0; Lamp::STATE_BYTES];
    retroflux_state::encode(&[u64::MAX, 0, 2], &mut bytes)?;
    host.session_mut().unserialize(&bytes)?;
    assert_eq!(
        host.run_frames(1).unwrap_err().to_string(),
        "clock overflow"
    );
    Ok(())
}
