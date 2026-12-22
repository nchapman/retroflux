use std::sync::Arc;

use retroflux_core::{Host, SaveState};
use retroflux_frontend::preview::{Preview, SLOT_COUNT, Slot, capture};
use retroflux_frontend::settings::Snapshot;
use retroflux_frontend::{Command, Status};
use retroflux_input::LiveInput;
use retroflux_player::{Player, State};
use retroflux_runtime::{AutosaveError, StateSlots};
use retroflux_sdk::{CoreError, Emulator, NativeSession};

use super::settings::Settings;
use super::{Discard, Menu, Saves};

pub(super) struct Actions {
    settings: Settings,
    snapshot: Arc<Snapshot>,
    slots: StateSlots,
    slot: Slot,
    toggled: bool,
    held: bool,
    fresh_frame: bool,
    pub saves: Saves,
}

impl Actions {
    pub fn new<E: Emulator>(
        settings: Settings,
        slots: StateSlots,
        input: &mut LiveInput<()>,
    ) -> Self {
        settings.front.apply_pads(input);
        Self {
            snapshot: settings.snapshot::<E>(),
            settings,
            slots,
            slot: Slot::default(),
            toggled: false,
            held: false,
            fresh_frame: false,
            saves: Saves::default(),
        }
    }

    fn fast_ratio(&self) -> Option<f32> {
        (self.held || self.toggled).then_some(f32::from(self.settings.front.fast))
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
            } else if self.fast_ratio().is_some() {
                Some("Fast forward")
            } else if self.muted() {
                Some("Muted")
            } else {
                None
            },
            ..Status::default()
        }
    }
}

impl<E: Emulator> Menu<NativeSession<E>> for Actions {
    fn speed(&self) -> Option<f32> {
        self.fast_ratio()
    }

    fn audible(&self) -> bool {
        !self.muted() && self.fast_ratio().is_none()
    }

    fn status(&mut self, paused: bool) -> Status {
        Status {
            message: std::mem::take(&mut self.saves.warning),
            ..self.snapshot(paused)
        }
    }

    fn published(&mut self) {
        self.fresh_frame = true;
    }

    fn pause(&mut self, session: &mut NativeSession<E>, host: &mut Host<'_>) -> Result<(), String> {
        match self.saves.checkpoint(session, host) {
            Ok(()) => (),
            Err(AutosaveError::Capture(e)) => return Err(format!("Reading save: {e}")),
            Err(AutosaveError::Publish(e)) => {
                eprintln!("{}: save failed, will retry: {e}", E::INFO.name)
            }
        }
        Ok(())
    }

    fn execute(
        &mut self,
        action: Command,
        session: &mut NativeSession<E>,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<Status, CoreError> {
        let paused = player.state() == State::Paused;
        let mut loaded = false;
        let number = self.slot.number;
        let message = match action {
            Command::Quit => unreachable!("quit is queued as stop"),
            Command::Edit(edit) => {
                let message = self.settings.edit(edit, session)?;
                self.settings.front.apply_pads(input);
                self.snapshot = self.settings.snapshot::<E>();
                message
            }
            Command::EffectUnavailable => {
                self.settings.disable_effect();
                self.snapshot = self.settings.snapshot::<E>();
                "Scanlines unavailable".into()
            }
            Command::ChangeDisc(_) => "Disc switching unavailable".into(),
            Command::Mute => {
                let muted = !self.muted();
                self.settings.front.sound = Some(!muted);
                self.snapshot = self.settings.snapshot::<E>();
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
            Command::ToggleFast => {
                self.toggled = !self.toggled;
                String::new()
            }
            Command::Reset => {
                session.reset()?;
                self.fresh_frame = false;
                "Reset".into()
            }
            Command::Slot(next) => {
                self.slot.number = (number + if next { 1 } else { SLOT_COUNT - 1 }) % SLOT_COUNT;
                if paused {
                    self.slot.preview = Preview::read(&self.slots, self.slot.number);
                    String::new()
                } else {
                    self.slot.preview = Preview::Pending;
                    format!("State slot {}", self.slot.number)
                }
            }
            Command::Preview => {
                self.slot.preview = Preview::read(&self.slots, number);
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
                    Some(image) => self.slots.save_with_preview(number, &bytes, &image),
                    None => self.slots.save(number, &bytes),
                };
                if let Err(error) = result {
                    eprintln!("Saving state {number}: {error}");
                    format!("Save failed slot {number}")
                } else {
                    self.slot.preview = Preview::read(&self.slots, number);
                    format!("Saved state {number}")
                }
            }
            Command::Load => match self.slots.load(number) {
                Ok(bytes) => {
                    match session.restore_state(&mut player.host(&mut Discard, input), &bytes) {
                        Ok(()) => {
                            self.fresh_frame = false;
                            loaded = true;
                            format!("Loaded state {number}")
                        }
                        Err(error) if !session.is_failed() && !session.is_shutdown() => {
                            eprintln!("Rejected state {number}: {error}");
                            format!("Load failed slot {number}")
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => {
                    eprintln!("Loading state {number}: {error}");
                    format!("Load failed slot {number}")
                }
            },
        };
        Ok(Status {
            message,
            loaded,
            ..self.snapshot(paused)
        })
    }
}
