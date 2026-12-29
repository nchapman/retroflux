//! Unpaced stepping and a monotonic playback clock without platform dependencies.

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

use retroflux_core::{AvInfo, AvSink, Host, RumbleMotor, Session, Step};

/// Run until the step budget is exhausted, the session requests shutdown or a step fails.
pub fn run_steps<S: Session>(
    session: &mut S,
    host: &mut Host<'_>,
    budget: usize,
) -> Result<Step, S::Error> {
    for _ in 0..budget {
        if session.step(host)? == Step::Shutdown {
            return Ok(Step::Shutdown);
        }
    }
    Ok(Step::Continue)
}

/// Record accepted AV changes in callback order for bounded headless runs.
#[derive(Default)]
pub struct AvHistory {
    changes: Vec<AvInfo>,
    rumble: Option<Vec<(u32, RumbleMotor, u16)>>,
}

impl AvHistory {
    /// Opt into recording every motor request for bounded tests.
    pub fn with_rumble() -> Self {
        Self {
            rumble: Some(Vec::new()),
            ..Self::default()
        }
    }

    /// Controller port, motor and requested strength, in submission order.
    pub fn rumble(&self) -> &[(u32, RumbleMotor, u16)] {
        self.rumble.as_deref().unwrap_or_default()
    }

    pub fn changes(&self) -> &[AvInfo] {
        &self.changes
    }
}

impl AvSink for AvHistory {
    fn supports_rumble(&self) -> bool {
        self.rumble.is_some()
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        let Some(history) = &mut self.rumble else {
            return false;
        };
        history.push((port, motor, strength));
        true
    }

    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }

        self.changes.push(info);
        true
    }
}
