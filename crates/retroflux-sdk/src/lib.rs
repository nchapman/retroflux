//! Safe Rust authoring API for native Retroflux emulators.
//! Implement [`Emulator`] and use [`NativeSession`] to run on any Retroflux host.

mod content;
mod firmware;
mod frame;
#[cfg(feature = "inspection")]
pub mod inspection;
mod memory;
mod options;
mod session;

pub use content::PathContent;
pub use firmware::{Firmware, FirmwareRequirement, MAX_FIRMWARE_BYTES, valid_firmware_name};
pub use frame::{FrameContext, Pixels, RendererAccess};
pub use memory::{BankWindow, InspectMemory, LogicalAddress, MemoryRegion};
pub use options::{CoreOption, InputDescriptor, OptionCategory, OptionMetadata};
pub use retroflux_core::{
    AvInfo, Button, Control, Device, Geometry, Joypad, Location, RumbleMotor, Step, StereoSample,
};
pub use retroflux_core::{PixelFormat, graphics::*};
pub use session::NativeSession;

/// Core-specific errors can be propagated with `?` without a shared error enum.
pub type CoreError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub extensions: &'static [&'static str],
    pub supports_no_content: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Ntsc,
    Pal,
}

/// Content is borrowed only during load. An empty file is distinct from no file.
#[derive(Clone, Copy, Debug)]
pub enum Content<'a> {
    None,
    Bytes(&'a [u8]),
}

/// Optional diagnostic execution. Use the same step implementation as
/// [`Emulator::run_frame`], emitting observations synchronously to the supplied
/// sink. For instance, implement this for `dyn retroflux_trace::timeline::Sink`
/// in an instrumented build. The normal session and libretro paths never
/// require this capability or retain an observer between calls.
pub trait ObservedEmulator<O: ?Sized>: Emulator {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        observer: &mut O,
    ) -> Result<Step, CoreError>;
}

/// One loaded machine. The SDK owns polling and host negotiation, not the machine state.
pub trait Emulator: Sized {
    const INFO: CoreInfo;
    /// Optional direct renderers. Existing software cores need not declare a format.
    const VIDEO: Video = Video::SOFTWARE;
    /// Fixed battery storage exposed through [`FrameContext::save_ram`], at most 16 MiB.
    const SAVE_RAM_BYTES: usize = 0;
    /// Independent real-time clock storage exposed through [`FrameContext::rtc`], at most 16 MiB.
    const RTC_BYTES: usize = 0;
    /// Machine snapshot size, excluding battery RAM and RTC. Zero disables snapshots.
    const STATE_BYTES: usize = 0;
    /// Require an opened file instead of bytes for supplied content. The export
    /// advertises `need_fullpath`; no-content support remains independent.
    const NEED_FULLPATH: bool = false;
    /// Receive ZIP, 7z and other archives as they are. Set this if the core reads
    /// archives itself. Otherwise libretro frontends extract a file that matches
    /// [`CoreInfo::extensions`], even if the archive's own extension is listed.
    /// Native sessions never extract, so hosts using them decide.
    const BLOCK_EXTRACT: bool = false;
    /// Optional BLAKE3 pins by exact declared firmware filename. A pin does
    /// not make an optional file required, but is enforced whenever supplied.
    const FIRMWARE_BLAKE3: &'static [(&'static str, [u8; 32])] = &[];
    /// Named files for [`Self::load_with_firmware`] or [`Self::load_path`]. Names must be unique even
    /// ignoring ASCII case. Hosts supply bytes explicitly; there is no SDK search path.
    const FIRMWARE: &'static [FirmwareRequirement] = &[];
    /// Startup choices for [`Self::load_configured`]. Unspecified choices use their defaults.
    const OPTIONS: &'static [CoreOption] = &[];

    /// Keys applied only during construction. Native live updates reject them
    /// without ending the session; the exporter reads them again on the next load.
    /// Mention the reload requirement in the option description for frontends.
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] = &[];

    const OPTION_CATEGORIES: &'static [OptionCategory] = &[];
    const OPTION_METADATA: &'static [OptionMetadata] = &[];
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &[];

    /// Additional joypad types for each densely described joypad port, in
    /// subclass order (0..=255). Keep this list fixed for the loaded content.
    fn joypad_subclasses(&self) -> &'static [&'static str] {
        &[]
    }

    /// Select a listed subclass or return to the loaded default (`None`).
    /// Preserve AV mode and storage sizes. The host still polls ordinary buttons.
    fn set_joypad_subclass(&mut self, _port: u32, _subclass: Option<u8>) {}

    fn load(content: Content<'_>) -> Result<Self, CoreError>;

    /// Construct a full-path machine with resolved options and validated firmware.
    /// Override when [`Self::NEED_FULLPATH`] is true. Check any required media
    /// pins and validate the image format before booting.
    fn load_path(
        _content: PathContent,
        _options: &[(&str, &str)],
        _firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        Err("core does not implement load_path".into())
    }

    /// Configured construction with all required firmware present and all supplied
    /// lengths checked. Options are resolved as for [`Self::load_configured`].
    /// Override to consume [`Firmware::get`] or reject an unrecognized revision.
    /// Cores loading bytes or no content with firmware must override this; the default refuses
    /// to silently ignore a declaration. Firmware-free cores continue through
    /// their existing configured load hook.
    fn load_with_firmware(
        content: Content<'_>,
        options: &[(&str, &str)],
        _firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        if !Self::FIRMWARE.is_empty() {
            return Err("core declares firmware but does not implement load_with_firmware".into());
        }
        Self::load_configured(content, options)
    }

    /// Construct the machine before the session samples AV and storage sizes.
    /// `options` contains one validated choice per declaration, in declaration order.
    /// Override this to select a different initial mode or handle startup-only options.
    /// The default applies the resolved choices to [`Self::load`] without changing AV.
    fn load_configured(content: Content<'_>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        let mut emulator = Self::load(content)?;
        let mode = emulator.av_info();
        for &(key, value) in options {
            emulator.set_option(key, value)?;
            if emulator.av_info() != mode {
                return Err("core changed the loaded AV mode".into());
            }
        }
        Ok(emulator)
    }

    /// After a frame, must reflect the last mode accepted by [`FrameContext::configure`].
    fn av_info(&self) -> AvInfo;
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError>;

    fn region(&self) -> Region {
        Region::Ntsc
    }

    /// Current system/work RAM for observation. Empty means unsupported.
    /// Return raw bytes in a fixed, documented order (e.g. physical banks in
    /// ascending order, without mirrors). Keep the length and layout constant
    /// for this load, including across reset and restore. The backing address
    /// may change. The libretro exporter accepts at most 16 MiB per view.
    ///
    /// Queries must not affect the machine. These borrows do not provide
    /// persistence or change what the emulator must serialize.
    fn system_ram(&self) -> &[u8] {
        &[]
    }

    /// Current video RAM, not rendered pixels. Same contract as [`Self::system_ram`].
    fn video_ram(&self) -> &[u8] {
        &[]
    }

    /// Whether this load draws on a GPU if the host has one that suits it.
    /// Sampled once after configured load. Return false when an option selects
    /// software: hosts then leave their graphics alone and expect the declared
    /// [`Self::VIDEO`] pixel fallback, without which declining fails the load.
    fn wants_hardware(&self) -> bool {
        true
    }

    /// How much larger than the core's ordinary frames this load may present,
    /// per axis. Sampled once after configured load, and always positive.
    /// Override when an option raises the internal resolution; the libretro
    /// exporter then reserves correspondingly larger bounds for this load only.
    fn video_scale(&self) -> u32 {
        1
    }

    /// Sampled once after configured load. Override for content-dependent RAM.
    fn save_ram_bytes(&self) -> usize {
        Self::SAVE_RAM_BYTES
    }

    /// Sampled once after configured load, like [`Self::save_ram_bytes`].
    fn rtc_bytes(&self) -> usize {
        Self::RTC_BYTES
    }

    /// Set power-on contents of nonempty battery RAM. Called once per load on
    /// zeroed bytes after configured load, before the host can restore a save.
    /// Never called on reset or snapshot restore.
    fn init_save_ram(&self, _bytes: &mut [u8]) {}

    /// Set power-on contents of nonempty RTC storage, like [`Self::init_save_ram`].
    fn init_rtc(&self, _bytes: &mut [u8]) {}

    /// Sampled once after configured load, at most 256 MiB.
    fn state_bytes(&self) -> usize {
        Self::STATE_BYTES
    }

    /// Reset machine state without changing the loaded AV mode.
    fn reset(&mut self);

    /// Write exactly the loaded [`Self::state_bytes`] count of machine state.
    fn serialize(&self, _bytes: &mut [u8]) -> Result<(), CoreError> {
        Err("save states are unsupported".into())
    }

    /// Opt in only after verifying that every rejected snapshot leaves all
    /// machine state unchanged, including state omitted from serialization.
    /// Without this guarantee the session must stop on a restore hook error.
    const ATOMIC_RESTORE: bool = false;

    /// Restore machine state without changing the loaded AV mode.
    /// Validate before mutation: on error leave the machine and its serialized
    /// bytes unchanged. See [`Self::ATOMIC_RESTORE`] for recovery policy.
    fn unserialize(&mut self, _bytes: &[u8]) -> Result<(), CoreError> {
        Err("save states are unsupported".into())
    }

    /// Apply a declared choice without changing the loaded AV mode.
    fn set_option(&mut self, _key: &str, _value: &str) -> Result<(), CoreError> {
        Err("core options are unsupported".into())
    }
}
