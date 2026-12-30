use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LiveMemory,
    MemoryDescriptor, MemoryLayout, MemorySource, NativeSession, Step,
};

struct Machine {
    ram: LiveMemory,
    mode: String,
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
    const STATE_BYTES: usize = 8;
    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        let mode = match content {
            Content::Bytes(bytes) => std::str::from_utf8(bytes)?.to_owned(),
            Content::None => String::new(),
        };
        Ok(Self {
            ram: LiveMemory::new(8),
            mode,
        })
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
            "no accessible memory" => {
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
    fn reset(&mut self) {
        self.ram.cells()[6].set(42)
    }
    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        for (byte, cell) in bytes.iter_mut().zip(self.ram.cells()) {
            *byte = cell.get();
        }
        Ok(())
    }
    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        for (cell, &byte) in self.ram.cells().iter().zip(bytes) {
            cell.set(byte);
        }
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
    let layout = session.memory_layout().unwrap();
    let memory = layout.system.as_ref().unwrap();
    assert_eq!(layout.achievements, Some(false));
    memory.cells()[6].set(33);
    for address in [0x84, 0x86, 0x8c, 0x8e] {
        assert_eq!(layout.read(&session, "CPU", address), Some(33));
    }
    assert_eq!(layout.read(&session, "cpu", 0x84), None);
    assert_eq!(layout.read(&session, "CPU", 0x94), None);
    assert_eq!(layout.read(&session, "CPU", 0x184), None);
    let mut state = [0; 8];
    session.serialize(&mut state).unwrap();
    session.reset().unwrap();
    assert_eq!(memory.cells()[6].get(), 42);
    session.unserialize(&state).unwrap();
    assert_eq!(memory.cells()[6].get(), 33);
    session.battery()[1].set(99);
    assert_eq!(layout.read(&session, "", 0x10), None);
    assert_eq!(layout.read(&session, "", 0x11), Some(99));
    assert_eq!(layout.read(&session, "", 0x12), None);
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
    let layout = session.memory_layout().unwrap();
    let (chip, index) = layout.resolve("CPU", 0x8f).unwrap();
    assert_eq!((chip.len, index), (8, 7));
    let session = NativeSession::<Machine>::load(Content::Bytes(b"tail")).unwrap();
    // 0xf becomes 7 after removing pin 1, then 3, then 1, plus offset 4.
    assert_eq!(
        session
            .memory_layout()
            .unwrap()
            .resolve("CPU", 0x8f)
            .unwrap()
            .1,
        5
    );
}
