use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LiveMemory, LoadConfig,
    LoadContent, MemoryDescriptor, MemoryLayout, MemorySource, NativeSession, Step,
};

struct Machine {
    ram: LiveMemory,
    mode: String,
    bank: u8,
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "bus",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    fn save_ram_bytes(&self) -> usize {
        if self.mode == "no accessible memory" {
            0
        } else {
            2
        }
    }
    const RTC_BYTES: usize = 1;
    const STATE_BYTES: usize = 9;
    const ATOMIC_RESTORE: bool = true;
    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let mode = match content {
            LoadContent::Bytes(bytes) => std::str::from_utf8(bytes)?.to_owned(),
            LoadContent::Path(_) => unreachable!(),
            LoadContent::None => String::new(),
        };
        Ok(Self {
            ram: LiveMemory::new(8),
            mode,
            bank: 0,
        })
    }
    fn system_ram(&self) -> &[u8] {
        match self.mode.as_str() {
            "legacy system" => &[1],
            "legacy video" | "no accessible memory" => &[],
            _ => panic!("live system view supplied"),
        }
    }
    fn video_ram(&self) -> &[u8] {
        match self.mode.as_str() {
            "legacy video" => &[1],
            "live views" => panic!("live video view supplied"),
            _ => &[],
        }
    }
    fn memory_layout(&self) -> MemoryLayout {
        let mut chip = MemoryDescriptor {
            source: MemorySource::Live(self.ram.clone()),
            space: "CPU",
            start: 0x80,
            select: 0xf0,
            disconnect: 2,
            offset: 4,
            len: 4,
            ..Default::default()
        };
        let mut save = MemoryDescriptor {
            source: MemorySource::SaveRam,
            start: 0x10,
            len: 2,
            ..Default::default()
        };
        match self.mode.as_str() {
            "offset overflow" => chip.offset = usize::MAX,
            "out of bounds" => chip.offset = 5,
            "embedded nul" => chip.space = "CPU\0",
            "unselected start" => chip.start = 0x81,
            "invalid linear length" => save.len = 3,
            "ambiguous name" => save.space = "CPUA",
            "long name" => chip.space = "123456789",
            "unaligned" => save.start = usize::MAX,
            "short RTC" => save.source = MemorySource::Rtc,
            "flagged hole" => {
                save.source = MemorySource::Unmapped;
                save.flags.save_ram = true;
            }
            "live views" => {
                return MemoryLayout {
                    system: Some(self.ram.clone()),
                    video: Some(self.ram.clone()),
                    achievements: Some(true),
                    ..Default::default()
                };
            }
            "legacy system" | "legacy video" | "no accessible memory" => {
                return MemoryLayout {
                    achievements: Some(true),
                    ..Default::default()
                };
            }
            "inferred overflow" => chip.len = 0,
            "ambiguous default" => save.space = "B",
            "punctuation" => save.space = "bad!",
            "inferred" => {
                chip.len = 0;
                chip.offset = 0;
            }
            "tail" => chip.len = 3,
            _ => {}
        }
        let hole = MemoryDescriptor {
            start: 0x10,
            len: 1,
            ..Default::default()
        };
        MemoryLayout {
            system: Some(self.ram.clone()),
            video: None,
            descriptors: vec![chip, hole, save],
            achievements: Some(false),
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        self.ram.cells()[6].set(42);
        Ok(())
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        bytes[..8].copy_from_slice(&self.ram.snapshot());
        bytes[8] = self.bank;
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let (&bank, ram) = bytes.split_last().ok_or("missing bank")?;
        if bank > 1 {
            return Err("invalid bank".into());
        }
        self.ram.copy_from_slice(ram)?;
        self.bank = bank;
        Ok(())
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
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
}

#[test]
fn live_views_share_bytes_mirrors_and_ordered_holes() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    let map = session.memory_map().unwrap();
    let memory = map.layout().system.as_ref().unwrap();
    assert_eq!(map.layout().achievements, Some(false));
    let view = map.view(&session).unwrap();
    assert!(matches!(
        view.video_ram().bytes(),
        std::borrow::Cow::Borrowed([])
    ));
    assert!(std::ptr::eq(view.backing(0).unwrap(), memory.cells()));
    assert!(view.backing(1).is_none());
    assert!(std::ptr::eq(view.backing(2).unwrap(), session.battery()));
    assert!(view.backing(3).is_none());
    memory.cells()[6].set(33);
    for address in [0x84, 0x86, 0x8c, 0x8e] {
        assert_eq!(view.read("CPU", address), Some(33));
    }
    assert_eq!(view.read("cpu", 0x84), None);
    assert_eq!(view.read("CPU", 0x94), None);
    assert_eq!(view.read("CPU", 0x184), None);
    let mut state = [0; 9];
    session.serialize(&mut state).unwrap();
    session.reset().unwrap();
    assert_eq!(memory.cells()[6].get(), 42);
    session.unserialize(&state).unwrap();
    assert_eq!(memory.cells()[6].get(), 33);
    session.battery()[1].set(99);
    let view = map.view(&session).unwrap();
    assert_eq!(view.read("", 0x10), None);
    assert_eq!(view.read("", 0x11), Some(99));
    assert_eq!(view.read("", 0x12), None);
}

#[test]
fn a_map_cannot_mix_live_ram_from_one_load_with_another_loads_battery() {
    let first = NativeSession::<Machine>::load(Content::None).unwrap();
    let second = NativeSession::<Machine>::load(Content::None).unwrap();
    let map = first.memory_map().unwrap();
    map.layout().system.as_ref().unwrap().cells()[6].set(1);
    first.battery()[1].set(10);
    second.battery()[1].set(20);
    let view = map.view(&first).unwrap();
    assert_eq!(view.read("CPU", 0x84), Some(1));
    assert_eq!(view.read("", 0x11), Some(10));
    assert!(map.view(&second).is_err());
    drop(first);
    assert!(map.view(&second).is_err());
}

#[test]
fn invalid_maps_fail_load() {
    for mode in [
        "offset overflow",
        "out of bounds",
        "embedded nul",
        "unselected start",
        "invalid linear length",
        "ambiguous name",
        "long name",
        "unaligned",
        "short RTC",
        "flagged hole",
        "no accessible memory",
        "inferred overflow",
        "ambiguous default",
        "punctuation",
    ] {
        assert!(
            NativeSession::<Machine>::load(Content::Bytes(mode.as_bytes())).is_err(),
            "mode {mode}"
        );
    }
}

#[test]
fn inferred_spans_and_non_power_of_two_chips() {
    let session = NativeSession::<Machine>::load(Content::Bytes(b"inferred")).unwrap();
    let layout = session.memory_map().unwrap();
    let (chip, index) = layout.resolve("CPU", 0x8f).unwrap();
    assert_eq!((chip.len, index), (8, 7));
    let session = NativeSession::<Machine>::load(Content::Bytes(b"tail")).unwrap();
    // 0xf becomes 7 after removing pin 1, then 3, then 1, plus offset 4.
    assert_eq!(
        session
            .memory_map()
            .unwrap()
            .resolve("CPU", 0x8f)
            .unwrap()
            .1,
        5
    );
}

#[test]
fn restore_leaves_ram_untouched_until_the_trailing_bank_is_valid() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    let map = session.memory_map().unwrap();
    let ram = map.layout().system.as_ref().unwrap();
    let mut state = [7; 9];
    assert!(session.unserialize(&state).is_err());
    let mut unchanged = [1; 9];
    session.serialize(&mut unchanged).unwrap();
    assert_eq!(unchanged, [0; 9]);
    assert_eq!(ram.cells()[6].get(), 0);

    state[8] = 1;
    session.unserialize(&state).unwrap();
    assert_eq!(ram.cells()[6].get(), 7);
    assert!(std::ptr::eq(
        ram.cells(),
        session
            .memory_map()
            .unwrap()
            .layout()
            .system
            .as_ref()
            .unwrap()
            .cells()
    ));
    session.serialize(&mut unchanged).unwrap();
    assert_eq!(unchanged, state);
}

#[test]
fn unmapped_live_views_bypass_legacy_hooks_during_achievement_validation() {
    let session = NativeSession::<Machine>::load(Content::Bytes(b"live views")).unwrap();
    let map = session.memory_map().unwrap();
    assert_eq!(map.layout().achievements, Some(true));
    let view = map.view(&session).unwrap();
    let before = view.system_ram().bytes();
    map.layout().system.as_ref().unwrap().cells()[0].set(7);
    assert_eq!(before[0], 0);
    assert_eq!(view.video_ram().bytes()[0], 7);
}

#[test]
fn live_battery_does_not_make_unmapped_snapshots_safe_for_achievements() {
    for mode in ["legacy system", "legacy video"] {
        let error = NativeSession::<Machine>::load(Content::Bytes(mode.as_bytes()))
            .err()
            .expect("stale RAM must fail load");
        assert!(error.to_string().contains("achievement"));
        assert!(error.to_string().contains(mode));
    }
}

#[test]
fn snapshots_and_detached_copies_do_not_alias_live_handles() {
    let ram = LiveMemory::new(3);
    let shared = ram.clone();
    ram.copy_from_slice(&[1, 2, 3]).unwrap();
    let snapshot = ram.snapshot();
    let staged = ram.detached_copy();
    assert_eq!(staged.snapshot(), snapshot);
    staged.cells()[0].set(4);
    assert_eq!(shared.snapshot(), [1, 2, 3]);
    for invalid in [&[9, 8][..], &[9, 8, 7, 6]] {
        assert!(ram.copy_from_slice(invalid).is_err());
        assert_eq!(shared.snapshot(), [1, 2, 3]);
    }
    ram.copy_from_slice(&staged.snapshot()).unwrap();
    assert_eq!(shared.snapshot(), [4, 2, 3]);
    assert_eq!(snapshot, [1, 2, 3]);
}
