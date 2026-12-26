//! Run a test hook immediately before a frame without exposing a failed session.

use super::{Channel, check_rejection, copy, equal};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, Firmware, FirmwareRequirement,
    FrameContext, InputDescriptor, ObservedEmulator, OptionCategory, OptionMetadata, Step,
};

pub(super) struct Probe<E>(E);

pub(super) struct Edit<'a, F> {
    pub at: usize,
    pub completed: usize,
    pub corrupt: Option<F>,
    pub memory: &'a [Channel],
}

impl<E: Emulator, F: FnOnce(&mut [u8])> ObservedEmulator<Edit<'_, F>> for Probe<E> {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        edit: &mut Edit<'_, F>,
    ) -> Result<Step, CoreError> {
        if edit.completed == edit.at {
            // NativeSession::unserialize is terminal on error. Test the core
            // hook directly, before it can consume the next input.
            let save = copy(frame.save_ram());
            let rtc = copy(frame.rtc());
            let system = edit
                .memory
                .contains(&Channel::System)
                .then(|| self.system_ram().to_vec());
            let vram = edit
                .memory
                .contains(&Channel::Vram)
                .then(|| self.video_ram().to_vec());
            let corrupt = edit.corrupt.take().ok_or("edit already applied")?;
            check_rejection(&mut self.0, corrupt)
                .map_err(|e| format!("after frame {}: {e}", edit.at))?;
            equal(Channel::Save, &save, &copy(frame.save_ram()))?;
            equal(Channel::Rtc, &rtc, &copy(frame.rtc()))?;
            if let Some(bytes) = system {
                equal(Channel::System, &bytes, self.system_ram())?;
            }
            if let Some(bytes) = vram {
                equal(Channel::Vram, &bytes, self.video_ram())?;
            }
        }
        edit.completed += 1;
        self.run_frame(frame)
    }
}

// Delegate the load, storage and observation hooks used by NativeSession and Checks.
impl<E: Emulator> Emulator for Probe<E> {
    const INFO: CoreInfo = E::INFO;
    const NEED_FULLPATH: bool = E::NEED_FULLPATH;
    const FIRMWARE_BLAKE3: &'static [(&'static str, [u8; 32])] = E::FIRMWARE_BLAKE3;
    const FIRMWARE: &'static [FirmwareRequirement] = E::FIRMWARE;
    const FIRMWARE_ARCHIVES: &'static [&'static str] = E::FIRMWARE_ARCHIVES;
    const FIRMWARE_BESIDE_CONTENT: bool = E::FIRMWARE_BESIDE_CONTENT;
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

    fn av_info(&self) -> AvInfo {
        self.0.av_info()
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.0.run_frame(frame)
    }

    fn reset(&mut self) {
        self.0.reset();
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

    fn system_ram(&self) -> &[u8] {
        self.0.system_ram()
    }

    fn video_ram(&self) -> &[u8] {
        self.0.video_ram()
    }

    fn state_bytes(&self) -> usize {
        self.0.state_bytes()
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.0.serialize(bytes)
    }
}
