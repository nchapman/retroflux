//! Unpaced stepping and a monotonic playback clock without platform dependencies.

mod clock;
mod drift;
mod options;
mod pacing;
pub use options::OptionFile;
mod save;
mod state;
mod storage;
pub use clock::PlaybackClock;
pub use drift::DriftControl;
pub use pacing::{PlaybackEvent, PlaybackLoop, StopPlayback, command_loop, playback_loop};
pub use save::{AutosaveError, PendingSave, SaveFile};
pub use state::StateSlots;
#[cfg(all(debug_assertions, feature = "storage-simulation"))]
pub use storage::{PUBLISH_PROBE, PublishStage};

use retroflux_core::{AvInfo, AvSink, Host, Session, Step};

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
}

impl AvHistory {
    pub fn changes(&self) -> &[AvInfo] {
        &self.changes
    }
}

impl AvSink for AvHistory {
    fn configure(&mut self, info: AvInfo) -> bool {
        if !info.is_valid() {
            return false;
        }

        self.changes.push(info);
        true
    }
}
