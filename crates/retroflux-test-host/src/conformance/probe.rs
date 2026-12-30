//! Run a test hook immediately before a frame without exposing a failed session.

use super::persistence::{copy, equal_subsystem};
use super::{Channel, View, check_rejection, equal};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, Firmware, FirmwareRequirement,
    FrameContext, InputDescriptor, MemoryLayout, ObservedEmulator, OptionCategory, OptionMetadata,
    PathContent, StateContext, StatePortability, StateSupport, Step, Subsystem, SubsystemContent,
    Video,
};

pub(super) struct Probe<E>(E);

pub(super) struct Edit<'a, F> {
    pub context: StateContext,
    pub corrupt: Option<F>,
    pub views: &'a [View],
    pub subsystem: Vec<(u32, Vec<u8>)>,
}

impl<E: Emulator, F: FnOnce(&mut [u8])> ObservedEmulator<Edit<'_, F>> for Probe<E> {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        edit: &mut Edit<'_, F>,
    ) -> Result<Step, CoreError> {
        // Call the hook directly: a session restore error may be terminal.
        let save = copy(frame.save_ram());
        let rtc = copy(frame.rtc());
        let mut snapshots = Vec::new();
        for view in edit.views {
            snapshots.push((view, view.read_core(&self.0)?.into_owned()));
        }
        let corrupt = edit.corrupt.take().ok_or("edit already applied")?;
        check_rejection(&mut self.0, edit.context, corrupt, |machine| {
            equal(Channel::Save, &save, &copy(frame.save_ram()))?;
            equal(Channel::Rtc, &rtc, &copy(frame.rtc()))?;
            for (id, bytes) in &edit.subsystem {
                let current = frame
                    .subsystem_memory(*id)
                    .ok_or("missing subsystem memory")?;
                equal_subsystem(*id, bytes, current)?;
            }
            for (view, bytes) in &snapshots {
                equal(view.channel, bytes, &view.read_core(machine)?)?;
            }
            Ok(())
        })?;
        self.run_frame(frame)
    }
}

impl View {
    // Inside the diagnostic step we only have the emulator. Compare against
    // the validated handles retained by the surrounding session consumer.
    fn read_core<'a, E: Emulator>(
        &self,
        machine: &'a E,
    ) -> Result<std::borrow::Cow<'a, [u8]>, CoreError> {
        self.observe(&machine.memory_layout(), || match self.channel {
            Channel::System => machine.system_ram(),
            Channel::Vram => machine.video_ram(),
            _ => unreachable!(),
        })
    }
}

// Delegate the load, storage and observation hooks used by NativeSession and Checks.
impl<E: Emulator> Emulator for Probe<E> {
    const STATE_SUPPORT: StateSupport = E::STATE_SUPPORT;
    const STATE_PORTABILITY: StatePortability = E::STATE_PORTABILITY;
    const ATOMIC_RESTORE: bool = E::ATOMIC_RESTORE;
    const INFO: CoreInfo = E::INFO;
    const VIDEO: Video = E::VIDEO;
    const SUBSYSTEMS: &'static [Subsystem] = E::SUBSYSTEMS;
    const NEED_FULLPATH: bool = E::NEED_FULLPATH;
    const BLOCK_EXTRACT: bool = E::BLOCK_EXTRACT;
    const FIRMWARE_BLAKE3: &'static [(&'static str, [u8; 32])] = E::FIRMWARE_BLAKE3;
    const FIRMWARE: &'static [FirmwareRequirement] = E::FIRMWARE;
    const OPTIONS: &'static [CoreOption] = E::OPTIONS;
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] = E::STARTUP_ONLY_OPTIONS;
    const OPTION_CATEGORIES: &'static [OptionCategory] = E::OPTION_CATEGORIES;
    const OPTION_METADATA: &'static [OptionMetadata] = E::OPTION_METADATA;
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = E::INPUT_DESCRIPTORS;

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        E::load(content).map(Self)
    }

    fn load_with_firmware(
        content: Content<'_>,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        E::load_with_firmware(content, options, firmware).map(Self)
    }

    fn load_path(
        content: PathContent,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        E::load_path(content, options, firmware).map(Self)
    }

    fn load_subsystem(
        id: u32,
        content: Vec<SubsystemContent<'_>>,
        options: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        E::load_subsystem(id, content, options, firmware).map(Self)
    }

    fn subsystem_memory_bytes(&self, id: u32) -> usize {
        self.0.subsystem_memory_bytes(id)
    }

    fn init_subsystem_memory(&self, id: u32, bytes: &mut [u8]) {
        self.0.init_subsystem_memory(id, bytes);
    }

    fn wants_hardware(&self) -> bool {
        self.0.wants_hardware()
    }

    fn av_info(&self) -> AvInfo {
        self.0.av_info()
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.0.run_frame(frame)
    }

    fn reset(&mut self) {
        self.0.reset();
    }

    fn video_scale(&self) -> u32 {
        self.0.video_scale()
    }

    fn save_ram_bytes(&self) -> usize {
        self.0.save_ram_bytes()
    }

    fn rtc_bytes(&self) -> usize {
        self.0.rtc_bytes()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        self.0.init_save_ram(bytes);
    }

    fn init_rtc(&self, bytes: &mut [u8]) {
        self.0.init_rtc(bytes);
    }

    fn memory_layout(&self) -> MemoryLayout {
        self.0.memory_layout()
    }

    fn system_ram(&self) -> &[u8] {
        self.0.system_ram()
    }

    fn video_ram(&self) -> &[u8] {
        self.0.video_ram()
    }

    fn state_bytes(&self) -> usize {
        self.0.state_bytes()
    }

    fn serialize_for(&self, context: StateContext, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.0.serialize_for(context, bytes)
    }

    fn unserialize_for(&mut self, context: StateContext, bytes: &[u8]) -> Result<(), CoreError> {
        self.0.unserialize_for(context, bytes)
    }
}
