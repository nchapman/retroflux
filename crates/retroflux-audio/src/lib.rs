//! Bounded device playback.

#[cfg(feature = "playback")]
mod device;
#[cfg(feature = "playback")]
mod queue;
#[cfg(feature = "playback")]
mod resample;
#[cfg(feature = "playback")]
mod sound;

#[cfg(feature = "playback")]
pub use device::Output;
#[cfg(feature = "device")]
pub use device::open_output_device;
#[cfg(feature = "playback")]
pub use queue::{Stats, StereoReader};
#[cfg(feature = "playback")]
pub use sound::{Sound, SoundError, SoundStats};
