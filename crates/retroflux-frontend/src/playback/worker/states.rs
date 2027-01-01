//! Load states without losing the game when the core turns one down, resume
//! from the last exit, and remember the inserted disc.
use std::io::{self, ErrorKind};
use std::path::Path;

use retroflux_core::{SaveState, Session, Step};
use retroflux_input::LiveInput;
use retroflux_libretro::{CoreError, LibretroCore, LibretroSession};
use retroflux_player::Player;
use retroflux_runtime::{BatteryId, ContentId, Disc, GameFiles, StateSlots};

use super::Discard;
use super::saves::Saves;

pub(super) enum Load {
    Done,
    /// The game continues as if nothing had happened.
    Refused(String),
    /// The core refused and couldn't go back. Its memory may be half changed.
    Broken(String),
}

/// Unlike RetroArch 69a4f0e, task_save.c:1009-1123, keep the earlier state
/// only long enough to roll back partial changes if the core refuses the load.
pub(super) fn load(
    session: &mut LibretroSession,
    player: &mut Player,
    input: &mut LiveInput<()>,
    bytes: &[u8],
) -> Result<Load, CoreError> {
    let mut discard = Discard;
    let host = &mut player.host(&mut discard, input);
    let before = match session.capture_state(host) {
        Ok(before) => Some(before),
        Err(CoreError::SaveState(_)) => None,
        Err(error) => return Err(error),
    };
    let reason = match session.restore_state(host, bytes) {
        Ok(()) => return Ok(Load::Done),
        Err(CoreError::SaveState(reason)) => reason.to_string(),
        Err(error) => return Err(error),
    };
    let Some(before) = before else {
        return Ok(Load::Broken(reason));
    };
    match session.restore_state(host, &before) {
        Ok(()) => Ok(Load::Refused(reason)),
        Err(CoreError::SaveState(_)) => Ok(Load::Broken(reason)),
        Err(error) => Err(error),
    }
}

/// The state that continues a game where the last clean exit left it.
pub(super) struct Resume {
    files: GameFiles,
    slots: StateSlots,
    /// Normally loaded after the first step.
    state: Option<Vec<u8>>,
    /// Keep the file on disk when replacing it: another version may read it.
    set_aside: bool,
}

impl Resume {
    /// `battery` identifies the saves from before the core could change them.
    pub fn open(
        files: &GameFiles,
        core: &str,
        content: ContentId,
        fresh: bool,
        battery: io::Result<BatteryId>,
    ) -> io::Result<(Self, Option<&'static str>)> {
        let mut resume = Self {
            slots: files.states(core, content)?,
            files: files.clone(),
            state: None,
            set_aside: false,
        };
        let mut warning = None;
        if !fresh {
            match battery.and_then(|battery| resume.slots.resume(battery)) {
                Ok(state) => resume.state = state,
                Err(error) => {
                    retroflux_core::log!("warning: skipping automatic resume: {error}");
                    resume.set_aside = true;
                    warning = Some(FAILED);
                }
            }
        }
        Ok((resume, warning))
    }

    pub fn slots(&self) -> &StateSlots {
        &self.slots
    }

    /// Replace the state on disk. Call this after publishing battery saves, so
    /// that the state is tied to the files it belongs with.
    pub fn commit(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.set_aside {
            match self.slots.set_aside_resume() {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => self.set_aside = false,
            }
        }
        self.slots.save_resume(bytes, self.files.battery_id()?)
    }
}

const FAILED: &str = "Couldn't resume; continuing from the last save";

pub(super) fn can_resume_paused(session: &LibretroSession) -> bool {
    session.core_name() == "Pulse"
}

/// Only Pulse is verified to restore before its first step. Failure cancels
/// this launch entirely: no reset, fallback play or publication on exit.
pub(super) fn resume_paused(
    saves: &mut Saves,
    session: &mut LibretroSession,
    player: &mut Player,
    input: &mut LiveInput<()>,
) -> Result<(), String> {
    let state = saves
        .resume
        .as_mut()
        .and_then(|r| r.state.take())
        .ok_or("No current automatic state")?;
    if !can_resume_paused(session) {
        return Err("Core cannot resume before the first step".into());
    }
    session
        .restore_state(&mut player.host(&mut Discard, input), &state)
        .map_err(|e| format!("Cannot restore automatic state: {e}"))?;
    player.video_sink_mut().invalidate();
    Ok(())
}

/// Some cores finish starting up only in their first step, and reject or crash
/// on states before it. RetroArch 69a4f0e, runloop.c:4364, queues its automatic
/// load, so it also happens after a step. Nobody sees or hears this one.
pub(super) fn resume(
    saves: &mut Saves,
    session: &mut LibretroSession,
    player: &mut Player,
    input: &mut LiveInput<()>,
) -> Result<bool, String> {
    let Some(state) = saves.resume.as_mut().and_then(|r| r.state.take()) else {
        return Ok(false);
    };
    let mut discard = Discard;
    let host = &mut player.host(&mut discard, input);
    if session.step(host).map_err(|e| e.to_string())? != Step::Continue {
        return Err("The game closed while starting".into());
    }
    let refusal = if session.supports_states(host).map_err(|e| e.to_string())? {
        match load(session, player, input, &state).map_err(|e| e.to_string())? {
            Load::Done => None,
            Load::Refused(reason) => Some(reason),
            Load::Broken(reason) => {
                // Start over, including the battery data from launch.
                let host = &mut player.host(&mut discard, input);
                session.reset(host).map_err(|e| e.to_string())?;
                saves.rewrite(session, host).map_err(|e| e.to_string())?;
                Some(reason)
            }
        }
    } else {
        Some("states unavailable".into())
    };
    if let Some(reason) = refusal {
        retroflux_core::log!("warning: automatic resume failed: {reason}");
        saves.warn(FAILED);
        saves.resume.as_mut().unwrap().set_aside = true;
    }
    player.video_sink_mut().invalidate();
    Ok(true)
}

/// Continue with the disc that was last in the drive. RetroArch 69a4f0e,
/// disk_control_interface.c:680-915, keeps the same record.
pub(super) struct DiscMemory {
    files: GameFiles,
    saved: Option<Disc>,
}

impl DiscMemory {
    /// Offer the disc before loading. Starting fresh begins with the first one.
    pub fn open(files: &GameFiles, core: &mut LibretroCore, fresh: bool) -> Self {
        let saved = files.disc();
        if !fresh && let Some(disc) = saved.as_ref().filter(|disc| disc.index > 0) {
            core.set_initial_disc(disc.index, &disc.path);
        }
        Self {
            files: files.clone(),
            saved,
        }
    }

    /// A core that doesn't check the path can insert the wrong disc after the
    /// playlist changes. Go back to the first one then.
    pub fn verify(&self, session: &mut LibretroSession) -> Result<(), CoreError> {
        let Some(saved) = self.saved.as_ref().filter(|disc| disc.index > 0) else {
            return Ok(());
        };
        if inserted(session)?.is_some_and(|disc| {
            disc.index == saved.index
                && Path::new(&disc.path).file_name() != Path::new(&saved.path).file_name()
        }) && let Err(error) = session.change_disc(0)
        {
            match error {
                CoreError::Disc(reason) => {
                    retroflux_core::log!("warning: inserting the first disc: {reason}")
                }
                error => return Err(error),
            }
        }
        Ok(())
    }

    pub fn save(&mut self, session: &mut LibretroSession) -> Result<(), CoreError> {
        let Some(disc) = inserted(session)? else {
            return Ok(());
        };
        if self.saved.as_ref() == Some(&disc) || (self.saved.is_none() && disc.index == 0) {
            return Ok(());
        }
        match self.files.save_disc(&disc) {
            Ok(()) => self.saved = Some(disc),
            Err(error) => retroflux_core::log!("warning: remembering the disc: {error}"),
        }
        Ok(())
    }
}

/// The disc in a drive that has others to choose from.
fn inserted(session: &mut LibretroSession) -> Result<Option<Disc>, CoreError> {
    let Some(index) = session
        .disc_status()?
        .filter(|status| status.count > 1)
        .and_then(|status| status.current)
    else {
        return Ok(None);
    };
    let path = session.disc_path(index)?;
    Ok(path.map(|path| Disc { index, path }))
}
