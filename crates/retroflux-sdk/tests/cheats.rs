use retroflux_sdk::{
    AvInfo, Cheats, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, NativeSession, Step,
};

#[derive(Default)]
struct Machine {
    slots: [u8; 2],
    changed_mode: bool,
}

impl Emulator for Machine {
    const INFO: CoreInfo = CoreInfo {
        name: "codes",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self::default())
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
    fn reset(&mut self) -> Result<(), CoreError> {
        panic!("clearing cheats must not reset the machine")
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
    fn system_ram(&self) -> &[u8] {
        &self.slots
    }
    fn cheats(&mut self) -> Option<&mut dyn Cheats> {
        Some(self)
    }
}

impl Cheats for Machine {
    fn set(&mut self, index: u32, enabled: bool, code: &str) -> Result<(), CoreError> {
        assert!(!code.is_empty() && !code.contains('\0'));
        let slot = self.slots.get_mut(index as usize).ok_or("bad index")?;
        let value = match code {
            "A" => 1,
            "B" => 2,
            "resize" => {
                self.changed_mode = true;
                return Err("invalid resize".into());
            }
            _ => return Err("bad code".into()),
        };
        *slot = value | if enabled { 0x80 } else { 0 };
        Ok(())
    }
    fn clear(&mut self) {
        if self.slots[0] == 2 {
            self.changed_mode = true;
        }
        self.slots.fill(0);
    }
}

#[test]
fn replacement_and_rejection_preserve_other_slots() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    session.set_cheat(1, true, "A").unwrap();
    session.set_cheat(0, true, "B").unwrap();
    assert!(session.supports_cheats());
    assert_eq!(session.system_ram(), [0x82, 0x81]);
    session.set_cheat(1, false, "B").unwrap();
    for code in ["", "A\0B", "bad"] {
        assert!(session.set_cheat(1, true, code).is_err());
    }
    assert!(session.set_cheat(u32::MAX, true, "A").is_err());
    assert_eq!(session.system_ram(), [0x82, 2]);
    session.clear_cheats().unwrap();
    assert_eq!(session.system_ram(), [0, 0]);
    session.set_cheat(1, true, "A").unwrap();
    assert_eq!(session.system_ram(), [0, 0x81]);
}

#[test]
fn mode_changes_are_fatal_on_set_rejection_and_clear() {
    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    assert!(session.set_cheat(1, true, "resize").is_err());
    assert!(session.is_failed());
    assert!(!session.supports_cheats());
    assert!(session.clear_cheats().is_err());

    let mut session = NativeSession::<Machine>::load(Content::None).unwrap();
    session.set_cheat(0, false, "B").unwrap();
    assert!(session.clear_cheats().is_err());
    assert!(session.is_failed());
    assert!(!session.supports_cheats());
    assert!(session.set_cheat(0, true, "A").is_err());
    assert_eq!(session.system_ram(), [0, 0]);
}

#[test]
fn unsupported_hooks_reject_without_ending_the_session() {
    struct Plain;
    impl Emulator for Plain {
        const INFO: CoreInfo = Machine::INFO;
        fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
            Ok(Self)
        }
        fn av_info(&self) -> AvInfo {
            Machine::default().av_info()
        }
        fn reset(&mut self) -> Result<(), CoreError> {
            Ok(())
        }
        fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
            Ok(Step::Continue)
        }
    }

    let mut session = NativeSession::<Plain>::load(Content::None).unwrap();
    assert!(!session.supports_cheats());
    assert!(!session.supports_disc_edits());
    for result in [session.set_cheat(0, true, "A"), session.clear_cheats()] {
        assert_eq!(result.unwrap_err().to_string(), "cheats are unsupported");
    }
    session.reset().unwrap();
}
