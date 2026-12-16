//! Safe Rust authoring API for native Retroflux emulators.
//! Implement [`Emulator`] and use [`NativeSession`] to run on any Retroflux host.

mod frame;
mod options;
mod session;

pub use frame::{FrameContext, Pixels};
pub use options::CoreOption;
pub use retroflux_core::{AvInfo, Control, Device, Geometry, Step, StereoSample};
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

/// Content is borrowed only during load. An empty file is distinct from no file.
#[derive(Clone, Copy, Debug)]
pub enum Content<'a> {
    None,
    Bytes(&'a [u8]),
}

/// One loaded machine. The SDK owns polling and host negotiation, not the machine state.
pub trait Emulator: Sized {
    const INFO: CoreInfo;
    /// Fixed battery storage exposed through [`FrameContext::save_ram`], at most 16 MiB.
    const SAVE_RAM_BYTES: usize = 0;
    /// Fixed machine snapshot size, excluding battery RAM. Zero disables snapshots.
    const STATE_BYTES: usize = 0;
    /// Defaults are applied immediately after load, before the first frame.
    const OPTIONS: &'static [CoreOption] = &[];

    fn load(content: Content<'_>) -> Result<Self, CoreError>;
    fn av_info(&self) -> AvInfo;
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError>;

    /// Reset machine state without changing the loaded AV mode.
    fn reset(&mut self);

    /// Write exactly `STATE_BYTES` bytes of machine state.
    fn serialize(&self, _bytes: &mut [u8]) -> Result<(), CoreError> {
        Err("save states are unsupported".into())
    }

    /// Restore machine state without changing the loaded AV mode.
    fn unserialize(&mut self, _bytes: &[u8]) -> Result<(), CoreError> {
        Err("save states are unsupported".into())
    }

    /// Apply a declared choice without changing the loaded AV mode.
    fn set_option(&mut self, _key: &str, _value: &str) -> Result<(), CoreError> {
        Err("core options are unsupported".into())
    }
}
