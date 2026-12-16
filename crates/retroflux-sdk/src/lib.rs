//! Safe Rust authoring API for native Retroflux emulators.
//! Implement [`Emulator`] and use [`NativeSession`] to run on any Retroflux host.

mod frame;
mod session;

pub use frame::{FrameContext, Pixels};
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

    fn load(content: Content<'_>) -> Result<Self, CoreError>;
    fn av_info(&self) -> AvInfo;
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError>;
    fn reset(&mut self);
}
