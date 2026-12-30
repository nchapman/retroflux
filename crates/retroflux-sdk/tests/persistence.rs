use retroflux_core::{
    AudioSink, AvSink, Host, InputSource, MAX_STATE_BYTES, Rtc, SaveRam, SaveState, VideoFrame,
    VideoSink,
};
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, Geometry,
    Load, LoadConfig, LoadContent, NativeSession, Region, Step, StereoSample,
};

#[derive(Default)]
struct Sink(usize);

impl AvSink for Sink {
    fn configure(&mut self, _: AvInfo) -> bool {
        self.0 += 1;
        true
    }
}
impl AudioSink for Sink {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}
impl VideoSink for Sink {
    fn submit_frame(&mut self, _: VideoFrame<'_>) {}
}
impl InputSource for Sink {
    fn poll(&mut self) {}
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}

fn with_host(run: impl FnOnce(&mut Host<'_>)) -> usize {
    let mut av = Sink::default();
    run(&mut Host {
        av: &mut av,
        video: &mut Sink::default(),
        audio: &mut Sink::default(),
        input: &mut Sink::default(),
    });
    av.0
}

#[test]
fn a_session_without_shared_live_memory_can_move_to_a_worker() {
    fn assert_send<T: Send>() {}
    assert_send::<NativeSession<Machine>>();
}

#[derive(Default)]
struct Machine {
    count: u8,
    increment: u8,
    changed_mode: bool,
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "counter",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    fn region(&self) -> Region {
        Region::Pal
    }
    fn save_ram_bytes(&self) -> usize {
        self.increment.into()
    }
    fn rtc_bytes(&self) -> usize {
        self.increment as usize + 1
    }
    fn state_bytes(&self) -> usize {
        self.increment as usize / 2
    }
    fn init_save_ram(&self, bytes: &mut [u8]) {
        assert_eq!(bytes, [0; 2]);
        bytes[0] = self.increment;
    }
    fn init_rtc(&self, bytes: &mut [u8]) {
        assert_eq!(bytes, [0; 3]);
        bytes[0] = self.increment + 1;
    }
    const OPTIONS: &'static [CoreOption] = &[CoreOption::new(
        "increment",
        "Increment",
        "two",
        &["one", "two", "resize"],
    )];

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        let mut machine = Self::default();
        for &(key, value) in config.options() {
            machine.set_option(key, value)?;
        }
        Ok(machine)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        if self.count == 252 {
            return Err("reset step failed".into());
        }
        self.changed_mode = self.count == 253;
        self.count = 0;
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: if self.changed_mode { 2 } else { 1 },
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let [counter, action] = frame.save_ram() else {
            panic!("wrong battery size")
        };
        counter.set(counter.get() + 1);
        let tick = &frame.rtc()[2];
        tick.set(tick.get() + 1);
        self.count += self.increment;
        match action.get() {
            0 => Ok(Step::Continue),
            1 => Ok(Step::Shutdown),
            _ => Err("frame failed".into()),
        }
    }
    fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        assert_eq!(key, "increment");
        match value {
            "one" => self.increment = 1,
            "two" => self.increment = 2,
            "resize" => {
                self.increment = 2;
                self.changed_mode = true;
            }
            _ => panic!("undeclared value"),
        }
        Ok(())
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes.copy_from_slice(&[self.count]);
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.count = bytes[0];
        self.changed_mode = self.count == 255;
        if self.count == 254 {
            return Err("bad snapshot".into());
        }
        Ok(())
    }
}

#[test]
fn restored_zeroes_survive_first_step_reset_and_state_restore() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    with_host(|host| {
        session.restore_save_ram(host, &[0; 2]).unwrap();
        session.restore_rtc(host, &[0; 3]).unwrap();
        session.step(host).unwrap();
        session.reset().unwrap();
        session.restore_state(host, &[7]).unwrap();
        let mut ram = [0; 2];
        let mut rtc = [0; 3];
        session.read_save_ram(host, &mut ram).unwrap();
        session.read_rtc(host, &mut rtc).unwrap();
        assert_eq!(ram, [1, 0]);
        assert_eq!(rtc, [0, 0, 1]);
    });
}

#[test]
fn snapshots_leave_stable_battery_and_live_options_alone() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    let pointer = session.battery().as_ptr();
    let configurations = with_host(|host| {
        assert_eq!(session.save_ram_size(host).unwrap(), 2);
        let mut ram = [9; 2];
        session.read_save_ram(host, &mut ram).unwrap();
        assert_eq!(ram, [2, 0]);
        session.restore_save_ram(host, &[7, 0]).unwrap();
        assert!(session.restore_save_ram(host, &[8]).is_err());
        assert!(session.read_save_ram(host, &mut [0; 3]).is_err());
        assert!(session.serialize(&mut [0; 2]).is_err());
        session.step(host).unwrap();
        let mut snapshot = [0];
        session.serialize(&mut snapshot).unwrap();
        assert_eq!(snapshot, [2]);
        assert!(session.set_option("unknown", "one").is_err());
        assert!(session.set_option("increment", "three").is_err());
        session.set_option("increment", "one").unwrap();
        session.step(host).unwrap();
        session.reset().unwrap();
        session.restore_state(host, &snapshot).unwrap();
        session.step(host).unwrap();
        assert_eq!(session.capture_state(host).unwrap(), [3]);
        session.read_save_ram(host, &mut ram).unwrap();
        assert_eq!(ram, [10, 0]);
    });
    assert_eq!(configurations, 2);
    assert_eq!(pointer, session.battery().as_ptr());
    session.unserialize(&[4]).unwrap();
    let mut bytes = [0];
    session.serialize(&mut bytes).unwrap();
    assert_eq!(bytes, [4]);
}

#[test]
fn persistent_subranges_are_exact_and_leave_neighbors_alone() {
    use retroflux_sdk::{read_cells, write_cells};
    let session = NativeSession::<Machine>::load(Content::None).unwrap();
    let (cart, unit) = session.battery().split_at(1);
    let mut dst = [9, 8];
    assert!(read_cells(cart, &mut dst).is_err());
    assert_eq!(dst, [9, 8]);
    assert!(write_cells(cart, &dst).is_err());
    write_cells(unit, &[7]).unwrap();
    read_cells(session.battery(), &mut dst).unwrap();
    assert_eq!(dst, [2, 7]);
    write_cells(&cart[..0], &[]).unwrap();
}

#[test]
fn failed_reset_is_reported_immediately_and_ends_the_session() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    session.unserialize(&[252]).unwrap();
    assert_eq!(
        session.reset().unwrap_err().to_string(),
        "reset step failed"
    );
    assert!(session.is_failed());
    assert!(session.reset().is_err());
    with_host(|host| {
        assert!(session.capture_state(host).is_err());
        assert!(session.step(host).is_err());
    });
}

#[test]
fn reset_reconfigures_on_the_next_step_but_av_drift_ends_the_session() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    let configurations = with_host(|host| {
        session.step(host).unwrap();
        session.reset().unwrap();
        assert_eq!(session.capture_state(host).unwrap(), [0]);
        session.step(host).unwrap();
        session.step(host).unwrap();
        assert_eq!(session.capture_state(host).unwrap(), [4]);
    });
    assert_eq!(configurations, 2);

    session.unserialize(&[253]).unwrap();
    assert!(session.reset().is_err());
    assert!(session.reset().is_err());
    let configurations = with_host(|host| {
        assert!(session.step(host).is_err());
        assert!(session.capture_state(host).is_err());
        assert!(session.read_save_ram(host, &mut [0; 2]).is_err());
    });
    assert_eq!(configurations, 0);
}

#[test]
fn clean_shutdown_allows_only_final_reads() {
    with_host(|host| {
        let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
        session.battery()[1].set(1);
        assert_eq!(session.step(host).unwrap(), Step::Shutdown);
        assert!(session.reset().is_err());
        assert!(session.step(host).is_err());
        assert!(session.set_option("increment", "one").is_err());
        assert!(session.restore_save_ram(host, &[0; 2]).is_err());
        assert!(session.restore_rtc(host, &[0; 3]).is_err());
        let mut rtc = [0; 3];
        session.read_rtc(host, &mut rtc).unwrap();
        assert_eq!(rtc, [3, 0, 1]);
        assert!(session.unserialize(&[3]).is_err());
        assert_eq!(session.capture_state(host).unwrap(), [2]);
        let mut bytes = [0; 2];
        session.read_save_ram(host, &mut bytes).unwrap();
        assert_eq!(bytes, [3, 1]);
    });
}

#[test]
fn rejected_state_size_leaves_the_machine_playable() {
    with_host(|host| {
        let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
        session.restore_state(host, &[3]).unwrap();
        for bytes in [&[][..], &[1, 2]] {
            assert!(session.restore_state(host, bytes).is_err());
            assert_eq!(session.capture_state(host).unwrap(), [3]);
        }
        assert_eq!(session.step(host).unwrap(), Step::Continue);
    });
}

#[test]
fn frame_errors_failed_restores_and_av_changes_are_terminal() {
    with_host(|host| {
        let check_failed = |session: &mut NativeSession<Machine>, host: &mut Host<'_>| {
            assert!(session.capture_state(host).is_err());
            assert!(session.read_save_ram(host, &mut [0; 2]).is_err());
            assert!(session.read_rtc(host, &mut [0; 3]).is_err());
            assert!(session.rtc_size(host).is_err());
            assert!(session.step(host).is_err());
        };
        for bytes in [&[254][..], &[255]] {
            let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
            assert!(session.restore_state(host, bytes).is_err());
            check_failed(&mut session, host);
        }
        let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
        assert!(session.set_option("increment", "resize").is_err());
        check_failed(&mut session, host);
        let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
        session.battery()[1].set(2);
        assert!(session.step(host).is_err());
        check_failed(&mut session, host);
    });
}

#[test]
fn loaded_sizes_follow_defaults_not_live_changes_and_clock_storage_is_stable() {
    with_host(|host| {
        let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
        assert_eq!(session.region(), Region::Pal);
        let clock = session.rtc().as_ptr();
        session.restore_rtc(host, &[4, 5, 6]).unwrap();
        assert!(session.restore_rtc(host, &[1]).is_err());
        assert!(session.read_rtc(host, &mut [0; 4]).is_err());
        session.set_option("increment", "one").unwrap();
        session.step(host).unwrap();
        session.reset().unwrap();
        session.restore_state(host, &[3]).unwrap();
        assert_eq!(session.state_bytes(), 1);
        assert_eq!(session.capture_state(host).unwrap(), [3]);
        assert_eq!(session.save_ram_size(host).unwrap(), 2);
        assert_eq!(session.rtc_size(host).unwrap(), 3);
        assert_eq!(clock, session.rtc().as_ptr());
        let mut rtc = [0; 3];
        session.read_rtc(host, &mut rtc).unwrap();
        assert_eq!(rtc, [4, 5, 7]);
    });
}

struct Minimal<const RAM: usize, const STATE: usize, const RTC: usize = 0>;
impl<const RAM: usize, const STATE: usize, const RTC: usize> Emulator for Minimal<RAM, STATE, RTC> {
    const RTC_BYTES: usize = RTC;
    const INFO: CoreInfo = Machine::INFO;
    const SAVE_RAM_BYTES: usize = RAM;
    const STATE_BYTES: usize = STATE;
    fn init_save_ram(&self, _: &mut [u8]) {
        panic!("absent or oversized regions must not be initialized")
    }
    fn init_rtc(&self, _: &mut [u8]) {
        panic!("absent or oversized regions must not be initialized")
    }
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        Machine::default().av_info()
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.copy_save_ram_into(&mut [])?;
        frame.copy_save_ram_from(&[])?;
        frame.copy_rtc_into(&mut [])?;
        frame.copy_rtc_from(&[])?;
        Ok(Step::Continue)
    }
}

#[test]
fn persistence_is_optional_and_bounded_before_allocation() {
    type ExcessRam = Minimal<{ 16 * 1024 * 1024 + 1 }, 0>;
    type ExcessRtc = Minimal<0, 0, { 16 * 1024 * 1024 + 1 }>;
    assert!(NativeSession::<ExcessRtc>::load(Content::None).is_err());
    type ExcessState = Minimal<0, { MAX_STATE_BYTES + 1 }>;
    assert!(NativeSession::<ExcessRam>::load(Content::None).is_err());
    assert!(NativeSession::<ExcessState>::load(Content::None).is_err());
    with_host(|host| {
        let mut session = NativeSession::<Minimal<0, 0>>::load(Content::None).unwrap();
        assert_eq!(session.region(), Region::Ntsc);
        assert_eq!(session.rtc_size(host).unwrap(), 0);
        assert_eq!(session.save_ram_size(host).unwrap(), 0);
        assert!(session.capture_state(host).is_err());
        assert!(session.set_option("key", "value").is_err());
        assert_eq!(session.step(host).unwrap(), Step::Continue);
    });
}

struct Configured(usize);

impl Emulator for Configured {
    const INFO: CoreInfo = Machine::INFO;
    const OPTIONS: &'static [CoreOption] = &[
        CoreOption::new("width", "Width", "2", &["4", "2"]).startup_only(),
        Machine::OPTIONS[0],
    ];

    fn load(content: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        assert!(matches!(content, LoadContent::Bytes([7])));
        let options = config.options();
        let [("width", width), ("increment", "two")] = options else {
            panic!("expected both choices in declaration order: {options:?}");
        };
        Ok(Self(width.parse()?))
    }
    fn av_info(&self) -> AvInfo {
        let mut av = Machine::default().av_info();
        av.geometry.width = self.0 as u32;
        av
    }
    fn save_ram_bytes(&self) -> usize {
        self.0
    }
    fn rtc_bytes(&self) -> usize {
        self.0 + 1
    }
    fn state_bytes(&self) -> usize {
        self.0 + 2
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
}

#[test]
fn configured_construction_precedes_av_and_storage_and_does_not_enable_live_changes() {
    let content = Content::Bytes(&[7]);
    let defaults = NativeSession::<Configured>::load(content).unwrap();
    assert_eq!(defaults.av_info().geometry.width, 2);
    let mut session =
        NativeSession::<Configured>::load(Load::content(content).options(&[("width", "4")]))
            .unwrap();
    assert_eq!(session.av_info().geometry.width, 4);
    assert_eq!(session.battery().len(), 4);
    assert_eq!(session.rtc().len(), 5);
    assert_eq!(session.state_bytes(), 6);
    let error = session.set_option("width", "2").unwrap_err();
    assert!(error.to_string().contains("reload"));
    session.reset().unwrap();
    assert_eq!(session.av_info().geometry.width, 4);
}

#[test]
fn malformed_choices_fail_before_construction() {
    for choices in [
        &[("unknown", "2")][..],
        &[("width", "8")],
        &[("width", "2"), ("width", "4")],
        &[("width", "2"), ("width", "2")],
    ] {
        // Configured panics if called without the expected content.
        assert!(
            NativeSession::<Configured>::load(Load::content(Content::None).options(choices))
                .is_err()
        );
    }
}

#[test]
fn initial_choice_can_select_a_mode_but_live_updates_cannot_resize() {
    let load = Load::content(Content::None).options(&[("increment", "resize")]);
    let session = NativeSession::<Machine>::load(load).unwrap();
    assert_eq!(session.av_info().geometry.width, 2);
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    assert!(session.set_option("increment", "resize").is_err());
    assert!(session.is_failed());
}

struct LocalState(u8);

impl Emulator for LocalState {
    const INFO: CoreInfo = Machine::INFO;
    const STATE_BYTES: usize = 1;
    const STATE_PORTABILITY: retroflux_sdk::StatePortability =
        retroflux_sdk::StatePortability::SameSession;
    const STATE_SUPPORT: retroflux_sdk::StateSupport = retroflux_sdk::StateSupport::Serialized;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(1))
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        Machine::default().av_info()
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[0] = self.0;
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        assert_ne!(bytes[0], 0, "persistent restore reached the decoder");
        self.0 = bytes[0];
        Ok(())
    }
}

#[test]
fn same_session_permits_explicit_local_snapshots_but_not_persistence() {
    use retroflux_sdk::StateContext;
    let mut session = NativeSession::<LocalState>::load(Content::None).unwrap();
    with_host(|host| {
        assert!(
            session
                .capture_state(host)
                .unwrap_err()
                .to_string()
                .contains("SameSession")
        );
        assert!(
            session
                .restore_state(host, &[0])
                .unwrap_err()
                .to_string()
                .contains("SameSession")
        );
    });
    assert_eq!(session.state_bytes_for(StateContext::SameBinary), 0);
    assert_eq!(session.state_bytes_for(StateContext::SameInstance), 1);
    let mut bytes = [0];
    session.serialize(&mut bytes).unwrap();
    assert_eq!(bytes, [1]);
    session.unserialize(&[2]).unwrap();
    session.serialize(&mut bytes).unwrap();
    assert_eq!(bytes, [2]);
}

struct Calendar(u64);

impl Emulator for Calendar {
    const INFO: CoreInfo = Machine::INFO;
    const RTC_BYTES: usize = 2;

    fn load(_: LoadContent<'_>, config: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(config.clock().unix_seconds()?))
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        Machine::default().av_info()
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        frame.copy_rtc_from(&[
            self.0.try_into()?,
            frame.clock().unix_seconds()?.try_into()?,
        ])?;
        Ok(Step::Continue)
    }
}

#[test]
fn clock_is_shared_across_load_and_frames_not_rewound_on_reset() {
    use retroflux_sdk::{FixedClock, SessionClock, UnixNanos, WallClock};
    use std::sync::atomic::{AtomicU8, Ordering};

    struct Counter(AtomicU8);
    impl WallClock for Counter {
        fn now(&self) -> UnixNanos {
            UnixNanos(i128::from(self.0.fetch_add(1, Ordering::Relaxed)) * 1_000_000_000)
        }
    }

    let mut session = NativeSession::<Calendar>::load(
        Load::content(Content::None).clock(&SessionClock::new(Counter(AtomicU8::new(17)))),
    )
    .unwrap();
    with_host(|host| {
        for second in [18, 19] {
            session.reset().unwrap();
            session.step(host).unwrap();
            let mut bytes = [0; 2];
            session.read_rtc(host, &mut bytes).unwrap();
            assert_eq!(bytes, [17, second]);
        }
    });
    let before_epoch = SessionClock::new(FixedClock(UnixNanos(-1)));
    assert!(
        Load::content(Content::None)
            .clock(&before_epoch)
            .build::<Calendar>()
            .is_err()
    );
}

#[test]
fn invalid_live_batch_leaves_the_machine_and_selection_alone() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    for key in ["unknown", "increment"] {
        assert!(
            session
                .set_options(&[("increment", "one"), (key, "one")])
                .is_err()
        );
    }
    with_host(|host| {
        session.step(host).unwrap();
        assert_eq!(session.capture_state(host).unwrap(), [2]);
    });
}

struct Transfer;

impl Emulator for Transfer {
    const INFO: CoreInfo = Machine::INFO;
    const SAVE_RAM_BYTES: usize = 2;
    const RTC_BYTES: usize = 3;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        Machine::default().av_info()
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        for len in [1, 4] {
            let mut dst = [99; 4];
            assert!(frame.copy_save_ram_into(&mut dst[..len]).is_err());
            assert!(frame.copy_rtc_into(&mut dst[..len]).is_err());
            assert_eq!(dst, [99; 4]);
            assert!(frame.copy_save_ram_from(&dst[..len]).is_err());
            assert!(frame.copy_rtc_from(&dst[..len]).is_err());
        }
        let mut ram = [0; 2];
        let mut rtc = [0; 3];
        frame.copy_save_ram_into(&mut ram)?;
        frame.copy_rtc_into(&mut rtc)?;
        assert_eq!(ram, [1, 2]);
        assert_eq!(rtc, [3, 4, 5]);
        frame.copy_save_ram_from(&[6, 7])?;
        frame.copy_rtc_from(&[8, 9, 10])?;
        assert_eq!(frame.save_ram()[0].get(), 6);
        frame.rtc()[0].set(11);
        Ok(Step::Continue)
    }
}

#[test]
fn exact_frame_transfers_share_host_storage_without_partial_copies() {
    let mut session = NativeSession::<Transfer>::load(Content::None).unwrap();
    with_host(|host| {
        session.restore_save_ram(host, &[1, 2]).unwrap();
        session.restore_rtc(host, &[3, 4, 5]).unwrap();
        session.step(host).unwrap();
        session.reset().unwrap();
        let mut ram = [0; 2];
        let mut rtc = [0; 3];
        session.read_save_ram(host, &mut ram).unwrap();
        session.read_rtc(host, &mut rtc).unwrap();
        assert_eq!(ram, [6, 7]);
        assert_eq!(rtc, [11, 9, 10]);
    });
}
