//! A monotonic playback clock without platform dependencies.

mod clock;
mod drift;
mod files;
mod options;
mod pacing;
pub use options::OptionFile;
mod save;
mod state;
mod storage;
mod subsystem;
pub use clock::PlaybackClock;
pub use drift::DriftControl;
pub use files::{BatteryId, Claim, ContentId, Disc, GameFiles, SaveFolders};
pub use pacing::{PlaybackEvent, PlaybackLoop, StopPlayback, command_loop, playback_loop};
pub use save::{AutosaveError, BatteryRam, PendingSave, SaveFile, ShorterSaves};
pub use state::{Overwritten, StateSlots};
#[cfg(all(debug_assertions, feature = "storage-simulation"))]
pub use storage::{PUBLISH_PROBE, PublishStage};
pub use subsystem::SubsystemIdentity;
