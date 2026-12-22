use std::path::PathBuf;
use std::sync::Arc;

use retroflux_core::{Host, SaveState};
use retroflux_frontend::preview::{Preview, SLOT_COUNT, Slot, capture};
use retroflux_frontend::settings::Snapshot;
use retroflux_frontend::{Command, Status};
use retroflux_input::LiveInput;
use retroflux_libretro::{CoreError, FastForwardOverride, LibretroSession};
use retroflux_player::{Player, State};
use retroflux_runtime::{AutosaveError, StateSlots};

use super::Discard;
use super::saves::Saves;
use super::settings::Settings;

pub(super) struct Actions {
    settings: Settings,
    snapshot: Arc<Snapshot>,
    directory: PathBuf,
    slots: Option<StateSlots>,
    request: Option<FastForwardOverride>,
    slot: Slot,
    toggled: bool,
    held: bool,
    pub fresh_frame: bool,
    pub saves: Saves,
}

impl Actions {
    pub fn new(
        settings: Settings,
        directory: PathBuf,
        saves: Saves,
        session: &mut LibretroSession,
    ) -> Result<Self, CoreError> {
        Ok(Self {
            snapshot: settings.snapshot(session)?,
            settings,
            directory,
            slots: None,
            request: None,
            slot: Slot::default(),
            toggled: false,
            held: false,
            fresh_frame: false,
            saves,
        })
    }

    pub fn refresh_speed(&mut self, session: &mut LibretroSession) -> bool {
        let visible = self.show_fast_forward();
        self.request = session.fast_forward_override();
        session.set_fast_forwarding(self.speed().is_some());
        visible != self.show_fast_forward()
    }

    pub fn speed(&self) -> Option<f32> {
        let user = self.held || self.toggled;
        match self.request {
            Some(r) if !r.active(user) => None,
            Some(r) if r.fast_forward => Some(r.ratio.max(0.0)),
            _ => user.then_some(f32::from(self.settings.front.fast)),
        }
    }

    fn show_fast_forward(&self) -> bool {
        self.speed().is_some()
            && self
                .request
                .is_none_or(|r| !r.fast_forward || r.notification)
    }

    fn muted(&self) -> bool {
        self.settings.front.sound == Some(false)
    }

    fn snapshot(&self, paused: bool) -> Status {
        Status {
            settings: Some(self.snapshot.clone()),
            slot: self.slot.clone(),
            indicator: if paused {
                Some("Paused")
            } else if self.show_fast_forward() {
                Some("Fast forward")
            } else if self.muted() {
                Some("Muted")
            } else {
                None
            },
            ..Status::default()
        }
    }

    pub fn audible(&self) -> bool {
        !self.muted() && self.speed().is_none()
    }

    pub fn status(&mut self, paused: bool) -> Status {
        Status {
            message: std::mem::take(&mut self.saves.warning),
            ..self.snapshot(paused)
        }
    }

    pub fn pause(
        &mut self,
        session: &mut LibretroSession,
        host: &mut Host<'_>,
    ) -> Result<(), String> {
        self.snapshot = self.settings.snapshot(session).map_err(|e| e.to_string())?;
        match self.saves.checkpoint(session, host) {
            Ok(()) => (),
            Err(AutosaveError::Capture(e)) => return Err(format!("Reading save: {e}")),
            Err(AutosaveError::Publish(e)) => {
                eprintln!("{}: save failed, will retry: {e}", session.core_name())
            }
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        action: Command,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<Status, CoreError> {
        let paused = player.state() == State::Paused;
        let mut loaded = false;
        let number = self.slot.number;
        let message = match action {
            Command::Quit => unreachable!("quit is queued as stop"),
            Command::Edit(edit) => {
                let message =
                    self.settings
                        .edit(edit, session, &mut player.host(&mut Discard, input))?;
                self.settings.front.apply_pads(input);
                self.snapshot = self.settings.snapshot(session)?;
                message
            }
            Command::EffectUnavailable => {
                self.settings.disable_effect();
                self.snapshot = self.settings.snapshot(session)?;
                "Scanlines unavailable".into()
            }
            Command::ChangeDisc(_) if !paused => "Pause to change discs".into(),
            Command::ChangeDisc(index) => {
                let message = match session.change_disc(index) {
                    Ok(()) => format!("Disc {} inserted", index + 1),
                    Err(CoreError::Disc(reason)) => format!("Disc change failed: {reason}"),
                    Err(error) => return Err(error),
                };
                self.snapshot = self.settings.snapshot(session)?;
                message
            }
            Command::Mute => {
                let muted = !self.muted();
                self.settings.front.sound = Some(!muted);
                self.snapshot = self.settings.snapshot(session)?;
                if muted { "Muted" } else { "Unmuted" }.into()
            }
            Command::HoldFast(active) => {
                self.held = active;
                if active && paused {
                    "Paused".into()
                } else {
                    String::new()
                }
            }
            Command::ToggleFast if paused => "Paused".into(),
            Command::ToggleFast if self.request.is_some_and(|r| r.inhibit_toggle) => {
                "Speed controlled by core".into()
            }
            Command::ToggleFast => {
                self.toggled = !self.toggled;
                String::new()
            }
            Command::Reset => {
                session.reset(&mut player.host(&mut Discard, input))?;
                self.fresh_frame = false;
                "Reset".into()
            }
            Command::Slot(next) => {
                self.slot.number = (number + if next { 1 } else { SLOT_COUNT - 1 }) % SLOT_COUNT;
                if paused {
                    self.state(Command::Preview, session, player, input, &mut loaded)?
                } else {
                    self.slot.preview = Preview::Pending;
                    format!("State slot {}", self.slot.number)
                }
            }
            Command::Preview | Command::Save | Command::Load => {
                self.state(action, session, player, input, &mut loaded)?
            }
        };
        Ok(Status {
            message,
            loaded,
            ..self.snapshot(paused)
        })
    }

    fn state(
        &mut self,
        action: Command,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
        loaded: &mut bool,
    ) -> Result<String, CoreError> {
        let number = self.slot.number;
        if !session.supports_states(&mut player.host(&mut Discard, input))? {
            self.slot.preview = Preview::Unavailable;
            return Ok("States unavailable".into());
        }
        // Defer hashing full-path media until the first slot request.
        let slots = match &self.slots {
            Some(slots) => slots,
            None => match session.content_reader().and_then(|reader| {
                StateSlots::new(
                    &self.directory,
                    session.core_name(),
                    session.core_version(),
                    reader,
                )
            }) {
                Ok(slots) => self.slots.insert(slots),
                Err(error) => {
                    eprintln!("Opening slots: {error}");
                    self.slot.preview = Preview::Unavailable;
                    return Ok("States unavailable".into());
                }
            },
        };
        Ok(match action {
            Command::Preview => {
                self.slot.preview = Preview::read(slots, number);
                String::new()
            }
            Command::Save => {
                let bytes = session.capture_state(&mut player.host(&mut Discard, input))?;
                // After reset/restore the displayed frame belongs to the old state.
                let image = if self.fresh_frame {
                    capture(player.video())
                } else {
                    None
                };
                let result = match image {
                    Some(image) => slots.save_with_preview(number, &bytes, &image),
                    None => slots.save(number, &bytes),
                };
                if let Err(error) = result {
                    eprintln!("Saving state {number}: {error}");
                    format!("Save failed slot {number}")
                } else {
                    self.slot.preview = Preview::read(slots, number);
                    format!("Saved state {number}")
                }
            }
            Command::Load => match slots.load(number) {
                Ok(bytes) => {
                    // A failed core restore may leave memory partially mutated.
                    session.restore_state(&mut player.host(&mut Discard, input), &bytes)?;
                    self.fresh_frame = false;
                    *loaded = true;
                    format!("Loaded state {number}")
                }
                Err(error) => {
                    eprintln!("Loading state {number}: {error}");
                    format!("Load failed slot {number}")
                }
            },
            _ => unreachable!("only slot commands"),
        })
    }
}
