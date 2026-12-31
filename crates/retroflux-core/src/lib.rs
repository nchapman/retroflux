//! Platform-independent contracts between a running session and its host.

mod audio;
pub mod graphics;
mod input;
mod video;

pub use audio::{AudioBuffer, AudioSink, StereoSample};
pub use input::{AnalogAxis, AnalogStick, Button, Control, Device, InputSource, Joypad};
pub use video::{Geometry, PixelFormat, VideoFrame, VideoSink};

/// Print a diagnostic line to stderr. Unlike `eprintln!`, never panic if the
/// terminal or pipe is gone: a game must still get to save.
#[macro_export]
macro_rules! log {
    ($($message:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr(), $($message)*);
    }};
}

/// A physical byte in a named memory region, independent of logical aliases
/// and the currently selected bank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub region: &'static str,
    pub offset: u64,
}

/// Complete configuration, including changes requested partway through a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvInfo {
    pub geometry: Geometry,
    pub frames_per_second: f64,
    /// Zero denotes video-only output with no audio clock.
    pub sample_rate_hz: f64,
}

impl AvInfo {
    /// Positive dimensions and frame rate, nonnegative sample rate and optional positive aspect ratio. All values must be finite.
    pub fn is_valid(self) -> bool {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        self.geometry.width > 0
            && self.geometry.height > 0
            && self
                .geometry
                .aspect_ratio
                .is_none_or(|ratio| positive(ratio.into()))
            && positive(self.frames_per_second)
            && self.sample_rate_hz.is_finite()
            && self.sample_rate_hz >= 0.0
    }
}

/// Independently controlled motors on a virtual controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RumbleMotor {
    Weak,
    Strong,
}

pub trait AvSink {
    /// Can the host receive motor state changes? Individual ports may still reject them.
    fn supports_rumble(&self) -> bool {
        false
    }

    /// Does a previously acknowledged nonzero request need to be sent again?
    /// Hosts that stop a motor independently (e.g. on disconnect) can invalidate
    /// the delivery cache without changing the emulated controller.
    fn rumble_needs_refresh(&self, _port: u32, _motor: RumbleMotor) -> bool {
        false
    }

    /// Set one controller motor (zero stops it, u16::MAX is full strength).
    /// Returns true when accepted. Hosts must silence motors when playback ends.
    fn set_rumble(&mut self, _port: u32, _motor: RumbleMotor, _strength: u16) -> bool {
        false
    }

    /// Apply the whole configuration in submission order. On rejection, keep the old one.
    #[must_use]
    fn configure(&mut self, info: AvInfo) -> bool;

    /// Request a transient message for the given number of emulated frames.
    /// False means the host does not provide notifications.
    fn message(&mut self, _text: &str, _frames: u32) -> bool {
        false
    }
}

/// Services borrowed for a synchronous call, not retained between steps.
pub struct Host<'a> {
    pub video: &'a mut dyn VideoSink,
    pub audio: &'a mut dyn AudioSink,
    pub input: &'a mut dyn InputSource,
    pub av: &'a mut dyn AvSink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    Shutdown,
}

/// An already initialized session. A failure or shutdown ends the run.
pub trait Session {
    type Error;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, Self::Error>;
}

/// Optional battery-backed memory. A zero size means no region is exposed.
/// Transfers are exact, synchronous copies, never borrowed core memory.
/// A final read is permitted after clean shutdown, before unload.
pub trait SaveRam: Session {
    fn save_ram_size(&mut self, host: &mut Host<'_>) -> Result<usize, Self::Error>;
    fn read_save_ram(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), Self::Error>;
    fn restore_save_ram(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// Battery-backed real-time clock data, independent of [`SaveRam`].
/// The same size and transfer rules as [`SaveRam`] apply.
pub trait Rtc: Session {
    fn rtc_size(&mut self, host: &mut Host<'_>) -> Result<usize, Self::Error>;
    fn read_rtc(&mut self, host: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), Self::Error>;
    fn restore_rtc(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// Maximum opaque save state payload, excluding any file metadata.
pub const MAX_STATE_BYTES: usize = 256 * 1024 * 1024;

/// Optional persistent snapshots of a loaded session. Payloads are nonempty,
/// at most [`MAX_STATE_BYTES`] long and may be incomplete for exact replay.
/// The caller must match the core, content and platform before restore. The core
/// may have changed version, so it must reject payloads that it can't read.
pub trait SaveState: Session {
    /// A final capture is permitted after clean shutdown, before unload.
    fn capture_state(&mut self, host: &mut Host<'_>) -> Result<Vec<u8>, Self::Error>;

    /// Restore into an active session and refresh AV settings. Treat failure as
    /// terminal unless the implementation explicitly reports a usable session.
    fn restore_state(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), Self::Error>;
}
