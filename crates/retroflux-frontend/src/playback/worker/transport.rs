use std::sync::Arc;

use crate::preview::{Preview, SLOT_COUNT, Slot, capture};
use crate::settings::Snapshot;
use crate::{Command, Status};
use retroflux_core::SaveState;
use retroflux_input::LiveInput;
use retroflux_libretro::{CoreError, FastForwardOverride, LibretroSession, Pacing};
use retroflux_player::{Player, State};
use retroflux_runtime::{Overwritten, StateSlots};

use super::Discard;
use super::saves::Saves;
use super::settings::{EditResult, Settings};
use super::states::{self, DiscMemory, Load};

pub(super) struct Actions {
    settings: Settings,
    snapshot: Arc<Snapshot>,
    slots: Option<StateSlots>,
    request: Option<FastForwardOverride>,
    slot: Slot,
    keys: SpeedKeys,
    undo: Option<Overwritten>,
    pub discs: DiscMemory,
    pub saves: Saves,
}

impl Actions {
    pub fn new(
        settings: Settings,
        saves: Saves,
        discs: DiscMemory,
        session: &mut LibretroSession,
        player: &Player,
    ) -> Result<Self, CoreError> {
        Ok(Self {
            snapshot: settings.snapshot(session, player)?,
            settings,
            slots: saves.states().cloned(),
            request: None,
            slot: Slot::default(),
            keys: SpeedKeys::default(),
            undo: None,
            discs,
            saves,
        })
    }

    pub fn refresh_speed(&mut self, session: &mut LibretroSession, paused: bool) -> bool {
        let visible = self.show_fast_forward();
        self.request = session.fast_forward_override();
        session.set_pacing(if paused {
            Pacing::FrameStepping
        } else {
            Pacing::Normal
        });
        session.set_fast_forward_ratio(if paused { None } else { self.speed() });
        visible != self.show_fast_forward()
    }

    pub fn speed(&self) -> Option<f32> {
        self.keys.ratio(self.request, self.settings.front.fast)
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
            undo: self.undo.as_ref().map(|_| crate::Undo::Save),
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

    pub fn after_advance(
        &mut self,
        session: &mut LibretroSession,
        player: &Player,
    ) -> Result<(), String> {
        // Frame advance stays in the menu, without a new pause transition.
        if self.snapshot.geometry != player.mode().map(|mode| mode.geometry) {
            self.snapshot = self
                .settings
                .snapshot(session, player)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn pause(
        &mut self,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<(), String> {
        // A key release may go to another window while suspended. Keep the
        // explicit toggle but never carry a momentary hold across a pause.
        self.keys.held = false;
        self.snapshot = self
            .settings
            .snapshot(session, player)
            .map_err(|e| e.to_string())?;
        // As on exit, a cancelled launch must not make the automatic resume
        // stale by publishing newer battery files before the first step.
        if player.stats().steps == 0 {
            return Ok(());
        }
        self.saves
            .checkpoint(session, &mut player.host(&mut Discard, input))?;
        self.discs.save(session).map_err(|e| e.to_string())
    }

    pub fn execute(
        &mut self,
        action: Command,
        audio: bool,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<Status, CoreError> {
        let paused = player.state() == State::Paused;
        let reset = action.is_reset();
        let mut menu_reset = None;
        let mut loaded = false;
        let mut menu_load = None;
        let mut menu_slot = None;
        let number = self.slot.number;
        let message = match action {
            Command::Quit => unreachable!("quit is queued as stop"),
            Command::Edit(edit) => {
                match self
                    .settings
                    .edit(edit, session, &mut player.host(&mut Discard, input))?
                {
                    // Saves and rejected edits still reply in order, with the same metadata.
                    EditResult::Reply(message) => message.into(),
                    EditResult::Refresh(message) => {
                        // Even reapplying an option can change visibility, geometry or rotation.
                        if let Some(mode) = player.mode() {
                            player
                                .video_sink_mut()
                                .publish(mode.geometry)
                                .map_err(CoreError::Callback)?;
                        }
                        let old = &self.snapshot.front;
                        let next = &self.settings.front;
                        if next.pads != old.pads || next.stick_dpad != old.stick_dpad {
                            next.apply_pads(input);
                        }
                        self.snapshot = self.settings.snapshot(session, player)?;
                        message.into()
                    }
                }
            }
            Command::EffectUnavailable => "Shader unavailable".into(),
            Command::ChangeDisc(_) if !paused => "Pause to change discs".into(),
            Command::ChangeDisc(index) => {
                // Even a refused selection can have opened the tray.
                player.video_sink_mut().invalidate();
                let message = match session.change_disc(index) {
                    Ok(()) => {
                        self.discs.save(session)?;
                        format!("Disc {} inserted", index + 1)
                    }
                    Err(CoreError::Disc(reason)) => format!("Disc change failed: {reason}"),
                    Err(error) => return Err(error),
                };
                self.snapshot = self.settings.snapshot(session, player)?;
                message
            }
            Command::Mute => {
                let message = mute(&mut self.settings.front.sound, audio);
                if audio {
                    self.snapshot = self.settings.snapshot(session, player)?;
                }
                message.into()
            }
            Command::HoldFast(_) | Command::ToggleFast => {
                self.keys.command(action, paused, self.request).into()
            }
            Command::Advance => "Pause to advance".into(),
            Command::Reset | Command::ResetFromMenu(_) => {
                session.reset(&mut player.host(&mut Discard, input))?;
                self.snapshot = self.settings.snapshot(session, player)?;
                if let Command::ResetFromMenu(request) = action {
                    menu_reset = Some(request);
                }
                "Reset".into()
            }
            Command::SelectSlot { number, request } => {
                menu_slot = Some(request);
                if number >= SLOT_COUNT {
                    "Invalid state slot".into()
                } else if !paused {
                    "Pause to select a slot".into()
                } else {
                    self.slot.number = number;
                    self.state(Command::Preview, session, player, input, &mut loaded)?
                }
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
            Command::LoadFromMenu(request) => {
                menu_load = Some(request);
                self.state(Command::Load, session, player, input, &mut loaded)?
            }
            Command::Preview | Command::Save | Command::Load | Command::Undo => {
                self.state(action, session, player, input, &mut loaded)?
            }
        };
        if reset || loaded {
            // The live backdrop belongs to the old timeline. Only the slot
            // card can show a saved image without running the core again.
            player.video_sink_mut().invalidate();
            if paused
                && !matches!(self.slot.preview, Preview::Unavailable)
                && let Some(slots) = &self.slots
            {
                self.slot.preview = Preview::read(slots, number);
            }
        }
        Ok(Status {
            message,
            loaded,
            menu_load,
            menu_slot,
            menu_reset,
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
        let supported = session.supports_states(&mut player.host(&mut Discard, input))?;
        let Some(slots) = self.slots.clone().filter(|_| supported) else {
            self.slot.preview = Preview::Unavailable;
            return Ok("States unavailable".into());
        };
        Ok(match action {
            Command::Preview => {
                self.slot.preview = Preview::read(&slots, number);
                String::new()
            }
            Command::Save => match self.save(&slots, session, player, input)? {
                Ok(()) => {
                    self.slot.preview = Preview::read(&slots, number);
                    format!("Saved state {number}")
                }
                Err(error) => {
                    retroflux_core::log!("Saving state {number}: {error}");
                    format!("Save failed slot {number}")
                }
            },
            Command::Load => {
                let result = match slots.load(number) {
                    Ok(bytes) => self.load(&bytes, session, player, input)?,
                    Err(error) => Err(error.to_string()),
                };
                match result {
                    Ok(()) => {
                        *loaded = true;
                        format!("Loaded state {number}")
                    }
                    Err(error) => {
                        retroflux_core::log!("Loading state {number}: {error}");
                        format!("Load failed slot {number}")
                    }
                }
            }
            Command::Undo => {
                let Some(old) = &self.undo else {
                    return Ok("Nothing to undo".into());
                };
                let slot = old.slot();
                let result = slots.before_save(slot).and_then(|newer| {
                    slots.undo_save(old)?;
                    Ok(newer)
                });
                if slot == number {
                    self.slot.preview = Preview::read(&slots, number);
                }
                match result {
                    Ok(newer) => {
                        self.undo = newer;
                        format!("Restored slot {slot}")
                    }
                    Err(error) => {
                        // Keep the old state available for another attempt.
                        retroflux_core::log!("Undoing: {error}");
                        "Undo failed".into()
                    }
                }
            }
            _ => unreachable!("only slot commands"),
        })
    }

    /// The outer error ends the game. The inner one leaves it running.
    fn save(
        &mut self,
        slots: &StateSlots,
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<Result<(), String>, CoreError> {
        let number = self.slot.number;
        let bytes = match session.capture_state(&mut player.host(&mut Discard, input)) {
            Ok(bytes) => bytes,
            // Some games can't be saved at every moment. Try again later.
            Err(CoreError::SaveState(reason)) => return Ok(Err(reason.to_string())),
            Err(error) => return Err(error),
        };
        let image = thumbnail(session, player);
        // An unreadable file can't be undone, but shouldn't block the slot.
        let old = slots.before_save(number).unwrap_or_default();
        let result = match image {
            Some(image) => slots.save_with_preview(number, &bytes, &image),
            None => slots.save(number, &bytes),
        };
        if result.is_ok() {
            self.undo = old;
        }
        Ok(result.map_err(|e| e.to_string()))
    }

    fn load(
        &mut self,
        bytes: &[u8],
        session: &mut LibretroSession,
        player: &mut Player,
        input: &mut LiveInput<()>,
    ) -> Result<Result<(), String>, CoreError> {
        // Most states also replace battery RAM. Save what's there first, so it
        // remains as the previous checkpoint.
        if player.state() != State::Paused
            && player.stats().steps > 0
            && let Err(error) = self
                .saves
                .checkpoint(session, &mut player.host(&mut Discard, input))
        {
            return Ok(Err(error));
        }
        match states::load(session, player, input, bytes)? {
            Load::Done => {
                self.undo = None;
                self.snapshot = self.settings.snapshot(session, player)?;
                Ok(Ok(()))
            }
            Load::Refused(reason) => Ok(Err(reason)),
            // The game's memory can't be trusted, so don't save from it.
            Load::Broken(_) => Err(CoreError::SaveState(
                "the core rejected the state and couldn't continue",
            )),
        }
    }
}

fn thumbnail(_session: &mut LibretroSession, player: &Player) -> Option<Vec<u8>> {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    if _session.presents_natively() {
        let (width, height, rgba) = _session
            .capture_native()
            .inspect_err(|e| retroflux_core::log!("Capturing native save preview: {e}"))
            .ok()??;
        return crate::preview::capture_rotated(
            width,
            height,
            &rgba,
            player.mode()?.geometry,
            retroflux_video::Rotation::new(_session.rotation()),
        );
    }
    #[cfg(all(target_os = "linux", feature = "gles"))]
    if let Some((frame, geometry)) = player.video().snapshot_gles() {
        let rgba = _session
            .capture_gles(&frame)
            .inspect_err(|e| retroflux_core::log!("Capturing GLES save preview: {e}"))
            .ok()?;
        return crate::preview::capture_rotated(
            frame.size.0,
            frame.size.1,
            &rgba,
            geometry,
            player.video().rotation(),
        );
    }
    capture(player.video())
}

// RetroArch 69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576, runloop.c:4463-4471,
// 6711-6731: a negative ratio inherits the frontend setting, and inhibition
// covers both hold and toggle. Keep physical releases even while inhibited.
#[derive(Default)]
pub(super) struct SpeedKeys {
    toggled: bool,
    held: bool,
}

impl SpeedKeys {
    pub fn ratio(&self, request: Option<FastForwardOverride>, fast: u8) -> Option<f32> {
        let user = self.held || self.toggled;
        if !request.map_or(user, |r| r.active(user)) {
            return None;
        }
        let forced = request.filter(|r| r.fast_forward && r.ratio >= 0.0);
        Some(forced.map_or(f32::from(fast), |r| r.ratio))
    }

    pub fn command(
        &mut self,
        action: Command,
        paused: bool,
        request: Option<FastForwardOverride>,
    ) -> &'static str {
        if let Command::HoldFast(active) = action {
            self.held = active;
            if !active {
                return "";
            }
        }
        if paused {
            return "Paused";
        }
        if request.is_some_and(|r| r.inhibit_toggle) {
            return "Speed controlled by core";
        }
        if action == Command::ToggleFast {
            self.toggled = !self.toggled;
        }
        ""
    }
}

pub(super) fn mute(sound: &mut Option<bool>, audio: bool) -> &'static str {
    if !audio {
        return "Audio disabled";
    }
    let muted = *sound != Some(false);
    *sound = Some(!muted);
    if muted { "Muted" } else { "Unmuted" }
}
