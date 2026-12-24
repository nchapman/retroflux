//! Commands cross to the session owner in the same queue as pause and advance.

use super::*;
use preview::SLOT_COUNT;
use retroflux_core::{Rtc, SaveRam, SaveState};
use retroflux_libretro::{CoreError, FastForwardOverride, LibretroSession};
use retroflux_runtime::StateSlots;

pub(super) trait Interactive: SaveState + SaveRam + Rtc {
    fn core(&mut self) -> Option<&mut LibretroSession> {
        None
    }
    fn command_error(error: Self::Error) -> Box<dyn std::error::Error>;
    fn soft_reset(&mut self, host: &mut Host<'_>) -> AppResult<()>;
    fn slots(&self, directory: &Path) -> AppResult<StateSlots>;
    fn supports_slots(&mut self, host: &mut Host<'_>) -> AppResult<bool>;
    fn speed_request(&self) -> Option<FastForwardOverride>;
}

impl Interactive for LibretroSession {
    fn core(&mut self) -> Option<&mut LibretroSession> {
        Some(self)
    }
    fn command_error(error: Self::Error) -> Box<dyn std::error::Error> {
        Box::new(error)
    }
    fn soft_reset(&mut self, host: &mut Host<'_>) -> AppResult<()> {
        Ok(self.reset(host)?)
    }
    fn slots(&self, directory: &Path) -> AppResult<StateSlots> {
        Ok(StateSlots::new(
            directory,
            self.core_name(),
            self.core_version(),
            self.content_reader()?,
        )?)
    }
    fn supports_slots(&mut self, host: &mut Host<'_>) -> AppResult<bool> {
        Ok(self.supports_states(host)?)
    }
    fn speed_request(&self) -> Option<FastForwardOverride> {
        self.fast_forward_override()
    }
}

#[derive(Default)]
pub(super) struct Transport {
    pub slot: preview::Slot,
    pub loaded: bool,
    slots: Option<StateSlots>,
    toggled: bool,
    held: bool,
    pub muted: bool,
    pub fast_ratio: f32,
    pub indicator: Option<&'static str>,
}

// Ordinary tray refusals leave the menu available for a retry. Callback
// failures and shutdown still follow the playback loop's normal exit path.
fn disc_notice(index: u32, result: Result<(), CoreError>) -> AppResult<String> {
    match result {
        Ok(()) => Ok(format!("Disc {} inserted", index + 1)),
        Err(CoreError::Disc(reason)) => Ok(format!("Disc change failed: {reason}")),
        Err(error) => Err(error.into()),
    }
}

impl Transport {
    pub fn speed(&mut self, request: Option<FastForwardOverride>, paused: bool) -> Option<f32> {
        let user = self.toggled || self.held;
        let active = !paused && request.map_or(user, |r| r.active(user));
        let forced = request.filter(|r| r.fast_forward);
        self.indicator = if paused {
            Some("Paused")
        } else if active && forced.is_none_or(|r| r.notification) {
            Some("Fast forward")
        } else if self.muted {
            Some("Muted")
        } else {
            None
        };
        active.then(|| forced.map_or(self.fast_ratio, |r| r.ratio.max(0.0)))
    }

    pub fn execute(
        &mut self,
        action: Command,
        playback: &mut Playback,
        session: &mut impl Interactive,
        directory: &Path,
        audio: bool,
        paused: bool,
    ) -> AppResult<String> {
        self.loaded = false;
        if !matches!(playback.recording, RecordingMode::Off) && action != Command::Mute {
            return Ok("Unavailable during recording or replay".into());
        }
        match action {
            Command::EffectUnavailable | Command::Edit(_) => {
                unreachable!("settings handled before transport")
            }
            Command::Quit => unreachable!("quit stops the playback loop before dispatch"),
            Command::ChangeDisc(index) => {
                if !paused {
                    return Ok("Pause to change discs".into());
                }
                let Some(core) = session.core() else {
                    return Ok("Disc switching unavailable".into());
                };
                disc_notice(index, core.change_disc(index))
            }
            Command::Reset => {
                session.soft_reset(&mut playback.host())?;
                playback.player.video_sink_mut().invalidate();
                Ok("Reset".into())
            }
            Command::Slot(next) => {
                self.slot.number =
                    (self.slot.number + if next { 1 } else { SLOT_COUNT - 1 }) % SLOT_COUNT;
                self.slot.preview = preview::Preview::Pending;
                if paused && playback.menu_pad.is_some() {
                    self.state(Command::Preview, session, playback, directory)
                } else {
                    Ok(format!("State slot {}", self.slot.number))
                }
            }
            Command::Save | Command::Load | Command::Preview => {
                self.state(action, session, playback, directory)
            }
            Command::Mute if !audio => Ok("Audio disabled".into()),
            Command::Mute => {
                self.muted = !self.muted;
                Ok(if self.muted { "Muted" } else { "Unmuted" }.into())
            }
            Command::HoldFast(active) => {
                self.held = active;
                if active && paused {
                    return Ok("Paused".into());
                }
                if active && session.speed_request().is_some_and(|r| r.inhibit_toggle) {
                    return Ok("Speed controlled by core".into());
                }
                Ok(String::new())
            }
            Command::ToggleFast => {
                if paused {
                    return Ok("Paused".into());
                }
                if session.speed_request().is_some_and(|r| r.inhibit_toggle) {
                    return Ok("Speed controlled by core".into());
                }
                self.toggled = !self.toggled;
                Ok(String::new())
            }
        }
    }

    fn state<S: Interactive>(
        &mut self,
        action: Command,
        session: &mut S,
        playback: &mut Playback,
        directory: &Path,
    ) -> AppResult<String> {
        let slot = self.slot.number;
        if action == Command::Preview {
            self.slot.preview = preview::Preview::Unavailable;
        }
        if !session.supports_slots(&mut playback.host())? {
            return Ok("States unavailable".into());
        }
        if self.slots.is_none()
            && let Some((slots, _)) = playback.saves.as_ref().and_then(|s| s.target.as_ref())
        {
            self.slots = Some(slots.clone());
        }
        let slots = match &self.slots {
            Some(slots) => slots,
            None => match session.slots(directory) {
                Ok(slots) => self.slots.insert(slots),
                Err(err) => {
                    eprintln!("opening state slots: {err}");
                    return Ok("States unavailable".into());
                }
            },
        };
        // Disk errors leave the session usable. A failed core call, particularly
        // unserialization, can leave it partially mutated and is terminal.
        if action == Command::Preview {
            self.slot.preview = preview::Preview::read(slots, slot);
            Ok(String::new())
        } else if action == Command::Save {
            let bytes = session
                .capture_state(&mut playback.host())
                .map_err(S::command_error)?;
            let thumbnail = playback.menu_pad.as_ref().and_then(|_| {
                #[cfg(target_os = "linux")]
                if let Some(core) = session.core().filter(|core| core.presents_natively()) {
                    let (width, height, rgba) = core
                        .capture_native()
                        .inspect_err(|e| eprintln!("capturing state preview: {e}"))
                        .ok()??;
                    return preview::capture_rgba(
                        width,
                        height,
                        &rgba,
                        playback.player.mode()?.geometry,
                    );
                }
                preview::capture(playback.player.video())
            });
            let result = match &thumbnail {
                Some(image) => slots.save_with_preview(slot, &bytes, image),
                None => slots.save(slot, &bytes),
            };
            if let Err(err) = result {
                eprintln!("saving state {slot}: {err}");
                return Ok(format!("Save failed slot {slot}"));
            }
            if playback.menu_pad.is_some() {
                self.slot.preview = preview::Preview::read(slots, slot);
            }
            Ok(format!("Saved state {slot}"))
        } else {
            let bytes = match slots.load(slot) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("loading state {slot}: {err}");
                    return Ok(format!("Load failed slot {slot}"));
                }
            };
            session
                .restore_state(&mut playback.host(), &bytes)
                .map_err(S::command_error)?;
            playback.player.video_sink_mut().invalidate();
            self.loaded = true;
            Ok(format!("Loaded state {slot}"))
        }
    }
}

#[cfg(test)]
mod tests {
    mod recovery;
    use super::*;

    #[test]
    fn disc_notices_number_from_one_and_distinguish_refusals_from_fatal_errors() {
        assert_eq!(disc_notice(1, Ok(())).unwrap(), "Disc 2 inserted");
        assert_eq!(
            disc_notice(1, Err(CoreError::Disc("tray open"))).unwrap(),
            "Disc change failed: tray open"
        );
        let error = disc_notice(1, Err(CoreError::Shutdown)).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<CoreError>(),
            Some(CoreError::Shutdown)
        ));
    }
}
