pub(crate) mod discs;

use std::cell::Cell;
use std::path::Path;

use retroflux_core::{AvInfo, Host, MAX_STATE_BYTES, Rtc, SaveRam, SaveState, Session};

use crate::frame::Submission;
use crate::{
    Content, CoreError, Emulator, Firmware, FrameContext, InspectMemory, Location, LogicalAddress,
    MemoryRegion, Region, Step,
};
use crate::{Execution, Generation, SessionId, StateContext, StatePortability, StateSupport};

mod states;

/// Adapt an emulator to the runtime without a dynamic library or C callbacks.
pub struct NativeSession<E> {
    emulator: E,
    battery: Box<[Cell<u8>]>,
    rtc: Box<[Cell<u8>]>,
    subsystem: Vec<crate::subsystem::Storage>,
    state_bytes: usize,
    mode: AvInfo,
    video_scale: u32,
    can_repeat: bool,
    started: bool,
    work_generation: Option<Generation>,
    graphics_id: SessionId,
    selection: Selection,
    state: State,
}

#[derive(Clone, Copy)]
enum Selection {
    Unselected,
    Pixels,
    Hardware(Generation),
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    NeedsConfiguration,
    Running,
    Shutdown,
    Failed,
}

#[cfg(feature = "inspection")]
impl<E: Emulator + crate::inspection::InspectState> NativeSession<E> {
    /// Capture only requested components. An empty selection queries capabilities alone.
    pub fn inspection(
        &self,
        domain: &str,
        frame: u64,
        components: &[&str],
    ) -> Result<crate::inspection::Report, CoreError> {
        use crate::inspection::{Reading, Report, SCHEMA, names};
        self.require_readable()?;
        let machine = &self.emulator;
        let mut report = Report {
            schema: SCHEMA.into(),
            core: E::INFO.name.into(),
            version: E::INFO.version.into(),
            domain: domain.into(),
            frame,
            capabilities: machine.capabilities(),
            readings: Vec::new(),
        };
        report.validate()?;
        names(components.iter().copied())?;
        for &name in components {
            report.capabilities.readable(name)?;
            report.readings.push(Reading {
                component: name.into(),
                sample: machine.inspect(name)?,
            });
        }
        report.validate()?;
        Ok(report)
    }
}

impl<E: Emulator + InspectMemory> InspectMemory for NativeSession<E> {
    fn regions(&self) -> &[MemoryRegion] {
        self.emulator.regions()
    }

    fn resolve(&self, address: LogicalAddress<'_>) -> Option<Location> {
        self.emulator.resolve(address)
    }

    fn peek(&self, location: Location) -> Option<u8> {
        self.emulator.peek(location)
    }

    fn peek_logical(&self, address: LogicalAddress<'_>) -> Option<u8> {
        self.emulator.peek_logical(address)
    }
}

impl<E: Emulator> NativeSession<E> {
    pub fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Self::load_with_options(content, &[])
    }

    /// Load with declared option overrides. Unknown keys, duplicate keys and
    /// undeclared values are rejected before constructing the machine.
    pub fn load_with_options(
        content: Content<'_>,
        choices: &[(&str, &str)],
    ) -> Result<Self, CoreError> {
        Self::load_with_firmware(content, choices, &[])
    }

    /// Supply startup overrides and borrowed `(filename, bytes)` pairs in any order.
    /// Reject unknown, repeated, incorrectly sized or missing required files before
    /// calling the emulator. Other load methods supply no firmware.
    ///
    /// ```
    /// use retroflux_sdk::{Content, CoreError, Emulator, NativeSession};
    ///
    /// fn boot<E: Emulator>(game: &[u8], boot: &[u8]) -> Result<NativeSession<E>, CoreError> {
    ///     NativeSession::load_with_firmware(Content::Bytes(game), &[], &[("boot.bin", boot)])
    /// }
    /// ```
    pub fn load_with_firmware(
        content: Content<'_>,
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
    ) -> Result<Self, CoreError> {
        if matches!(content, Content::None) && !E::INFO.supports_no_content {
            return Err(format!("{} requires content", E::INFO.name).into());
        }
        if E::NEED_FULLPATH && matches!(content, Content::Bytes(_)) {
            return Err("core requires full-path content".into());
        }
        Self::construct(choices, files, |options, firmware| {
            E::load_with_firmware(content, options, firmware)
        })
    }

    /// Load a stable, nonempty regular file by absolute path. Supply options
    /// and firmware as for [`Self::load_with_firmware`]. The SDK passes the open
    /// handle and path to [`Emulator::load_path`] without reading the image.
    pub fn load_path(
        path: &Path,
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
    ) -> Result<Self, CoreError> {
        if !E::NEED_FULLPATH {
            return Err("core does not accept full-path content".into());
        }
        Self::construct(choices, files, |options, firmware| {
            let content = crate::PathContent::open(path, E::INFO.extensions)?;
            E::load_path(content, options, firmware)
        })
    }

    /// Load as in [`Self::load_path`] and query the mounted machine once,
    /// before it can advance. A multi-file core can supply a save identity
    /// covering its tracks, not just the bytes of the selected descriptor.
    pub fn load_path_with_metadata<T>(
        path: &Path,
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
        metadata: impl FnOnce(&E) -> T,
    ) -> Result<(Self, T), CoreError> {
        let session = Self::load_path(path, choices, files)?;
        let value = metadata(&session.emulator);
        Ok((session, value))
    }

    /// Load one of the declared modes, supplying options and firmware exactly
    /// as for [`Self::load_with_firmware`]. Omitted slots retain their positions.
    pub fn load_subsystem(
        id: u32,
        inputs: &[crate::SubsystemInput<'_>],
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
    ) -> Result<Self, CoreError> {
        crate::Subsystem::validate_all(E::SUBSYSTEMS)?;
        let mode = E::SUBSYSTEMS
            .iter()
            .find(|mode| mode.id == id)
            .ok_or("unknown subsystem")?;
        let mut session = Self::construct(choices, files, |options, firmware| {
            E::load_subsystem(id, mode.prepare(inputs)?, options, firmware)
        })?;
        let mut remaining = 16 * 1024 * 1024;
        for (slot, input) in mode.slots.iter().zip(inputs) {
            if matches!(input, crate::SubsystemInput::Missing) {
                continue;
            }
            for region in slot.memory {
                let id = region.id;
                let size = session.emulator.subsystem_memory_bytes(id);
                if size > remaining {
                    return Err("subsystem memory exceeds 16 MiB".into());
                }
                remaining -= size;
                if size != 0 {
                    let bytes = power_on_memory(size, |bytes| {
                        session.emulator.init_subsystem_memory(id, bytes)
                    });
                    session
                        .subsystem
                        .push(crate::subsystem::Storage { id, bytes });
                }
            }
        }
        Ok(session)
    }

    /// Active nonempty storage in slot then region declaration order, with
    /// the same pointer lifetime and access rules as [`Self::battery`].
    pub fn subsystem_memory(&self) -> impl Iterator<Item = (u32, &[Cell<u8>])> {
        self.subsystem
            .iter()
            .map(|region| (region.id, region.bytes.as_ref()))
    }

    fn construct(
        choices: &[(&str, &str)],
        files: &[(&str, &[u8])],
        load: impl FnOnce(&[(&str, &str)], Firmware<'_>) -> Result<E, CoreError>,
    ) -> Result<Self, CoreError> {
        E::VIDEO.validate()?;
        crate::options::validate_definitions::<E>()?;
        let options = crate::options::resolve::<E>(choices)?;
        let firmware = Firmware::validate(E::FIRMWARE, E::FIRMWARE_BLAKE3, files)?;
        let emulator = load(&options, firmware)?;
        let mode = emulator.av_info();
        let video_scale = emulator.video_scale();
        if video_scale == 0 {
            return Err("video scale must be positive".into());
        }
        let selection = if E::VIDEO.hardware() && emulator.wants_hardware() {
            Selection::Unselected
        } else if E::VIDEO.hardware() && E::VIDEO.pixels().is_none() {
            return Err("declined hardware video without a pixel fallback".into());
        } else {
            Selection::Pixels
        };
        let save_ram_bytes = emulator.save_ram_bytes();
        let rtc_bytes = emulator.rtc_bytes();
        let state_bytes = emulator.state_bytes();
        if save_ram_bytes > 16 * 1024 * 1024 {
            return Err("battery RAM exceeds 16 MiB".into());
        }
        if rtc_bytes > 16 * 1024 * 1024 {
            return Err("RTC exceeds 16 MiB".into());
        }
        if E::STATE_SUPPORT == StateSupport::Deterministic
            && E::STATE_PORTABILITY != StatePortability::Portable
        {
            return Err("deterministic states must be portable".into());
        }
        if state_bytes > MAX_STATE_BYTES {
            return Err("machine state exceeds MAX_STATE_BYTES".into());
        }
        let mut memory = emulator.memory_layout();
        memory.validate(&emulator, save_ram_bytes, rtc_bytes)?;
        let battery = power_on_memory(save_ram_bytes, |bytes| emulator.init_save_ram(bytes));
        let rtc = power_on_memory(rtc_bytes, |bytes| emulator.init_rtc(bytes));
        Ok(Self {
            emulator,
            mode,
            video_scale,
            can_repeat: false,
            started: false,
            work_generation: None,
            graphics_id: SessionId::new(),
            selection,
            battery,
            rtc,
            subsystem: Vec::new(),
            state_bytes,
            state: State::NeedsConfiguration,
        })
    }

    /// Bind a host's graphics provider to this load, independently of its address.
    pub fn graphics_id(&self) -> SessionId {
        self.graphics_id
    }

    /// Whether this load may still use a graphics provider, or already does.
    pub fn wants_hardware(&self) -> bool {
        !matches!(self.selection, Selection::Pixels)
    }

    /// Query the loaded machine without advancing it or configuring a host.
    pub fn av_info(&self) -> AvInfo {
        self.mode
    }

    /// Largest frame scale the core chose at load.
    pub fn video_scale(&self) -> u32 {
        self.video_scale
    }

    pub fn region(&self) -> Region {
        self.emulator.region()
    }

    pub fn state_bytes(&self) -> usize {
        self.state_bytes
    }

    /// Obtain a validated layout once and retain it between steps. Keeping the
    /// shared handles with the consumer preserves `Send` for unrelated cores.
    pub fn memory_map(&self) -> Result<crate::MemoryMap, CoreError> {
        self.require_readable()?;
        let mut layout = self.emulator.memory_layout();
        let mask = layout.validate(&self.emulator, self.battery.len(), self.rtc.len())?;
        Ok(crate::MemoryMap::new(self.graphics_id, layout, mask))
    }

    /// Borrow only the legacy [`Emulator::system_ram`] slice. For live-first
    /// observation use [`Self::memory_map`] and [`crate::MemoryView::system_ram`].
    pub fn system_ram(&self) -> &[u8] {
        self.emulator.system_ram()
    }

    /// Borrow only the legacy [`Emulator::video_ram`] slice. For live-first
    /// observation use [`Self::memory_map`] and [`crate::MemoryView::video_ram`].
    pub fn video_ram(&self) -> &[u8] {
        self.emulator.video_ram()
    }

    /// Fixed storage valid until unload. A frontend may retain the cell pointer
    /// and access it between synchronous calls, never concurrently with the core.
    pub fn battery(&self) -> &[Cell<u8>] {
        &self.battery
    }

    /// Independent clock storage with the same lifetime as [`Self::battery`].
    pub fn rtc(&self) -> &[Cell<u8>] {
        &self.rtc
    }

    /// Query an active drive without exposing unchecked mutation to hosts.
    pub fn disc_drive(&mut self) -> Option<&dyn crate::DiscDrive> {
        self.require_active().ok()?;
        if E::DISC_CONTROL == crate::DiscControl::None {
            return None;
        }
        Some(self.emulator.disc_drive()?)
    }

    /// Joypad choices for the loaded system, excluding the default pad.
    pub fn joypad_subclasses(&self) -> &'static [&'static str] {
        self.emulator.joypad_subclasses()
    }

    /// Apply a controller selection between frames. Reject stale host settings
    /// before touching the core.
    pub fn set_joypad_subclass(
        &mut self,
        port: u32,
        subclass: Option<u8>,
    ) -> Result<(), CoreError> {
        self.require_active()?;
        if !E::INPUT_DESCRIPTORS
            .iter()
            .any(|input| input.port == port && input.control.device == crate::Device::Joypad)
            || subclass.is_some_and(|id| usize::from(id) >= self.joypad_subclasses().len())
        {
            return Err("unsupported joypad selection".into());
        }
        self.with_fixed_av(|emulator| {
            emulator.set_joypad_subclass(port, subclass);
            Ok(())
        })
    }

    /// Whether this active load accepts core-native cheats. Does not set or clear codes.
    pub fn supports_cheats(&mut self) -> bool {
        self.require_active().is_ok() && self.emulator.cheats().is_some()
    }

    /// Set or replace a core-native cheat between frames. A rejected code
    /// leaves the previous entry and session intact.
    pub fn set_cheat(&mut self, index: u32, enabled: bool, code: &str) -> Result<(), CoreError> {
        self.require_active()?;
        if code.is_empty() || code.contains('\0') {
            return Err("cheat code must be nonempty and NUL-free".into());
        }
        self.apply_fixed_av(true, |emulator| {
            emulator
                .cheats()
                .ok_or("cheats are unsupported")?
                .set(index, enabled, code)
        })
    }

    /// Clear all core-native cheats between frames, without a machine reset.
    pub fn clear_cheats(&mut self) -> Result<(), CoreError> {
        self.require_active()?;
        self.apply_fixed_av(true, |emulator| {
            emulator.cheats().ok_or("cheats are unsupported")?.clear();
            Ok(())
        })
    }

    pub fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        self.require_active()?;
        crate::options::validate_choice::<E>(key, value)?;
        if E::STARTUP_ONLY_OPTIONS.contains(&key) {
            return Err(format!("option {key:?} requires a reload").into());
        }
        self.with_fixed_av(|emulator| emulator.set_option(key, value))
    }

    /// Capture only machine state. Clean shutdown still permits a final capture.
    /// For [`StatePortability::SameSession`] keep these bytes within this load.
    pub fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.serialize_for(StateContext::Normal, bytes)
    }

    /// Restore without host callbacks. Invalid lengths never reach the core.
    /// For [`StatePortability::SameSession`] use bytes from this load only.
    pub fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.unserialize_for(StateContext::Normal, bytes)
    }

    fn check_state_size(expected: usize, size: usize) -> Result<(), CoreError> {
        if expected == 0 {
            return Err("save states are unsupported".into());
        }
        if size != expected {
            return Err(format!("expected {expected} state bytes, got {size}").into());
        }
        Ok(())
    }

    fn with_fixed_av(
        &mut self,
        apply: impl FnOnce(&mut E) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        self.apply_fixed_av(false, apply)
    }

    fn apply_fixed_av(
        &mut self,
        atomic: bool,
        apply: impl FnOnce(&mut E) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        // A panic or a partially applied mutation must leave the session failed.
        let previous = std::mem::replace(&mut self.state, State::Failed);
        if let Err(error) = apply(&mut self.emulator) {
            if atomic && self.emulator.av_info() == self.mode {
                self.state = previous;
            }
            return Err(error);
        }
        if self.emulator.av_info() != self.mode {
            return Err("core changed the loaded AV mode".into());
        }
        // Reset, restore and live options can all change what the next image
        // means, even if the host still has pixels of the right dimensions.
        self.can_repeat = false;
        self.work_generation = None;
        self.state = previous;
        Ok(())
    }

    /// A failed machine must not be stepped or saved.
    pub fn is_failed(&self) -> bool {
        self.state == State::Failed
    }

    /// The machine has requested a clean stop but still permits final capture.
    pub fn is_shutdown(&self) -> bool {
        self.state == State::Shutdown
    }

    fn require_active(&self) -> Result<(), CoreError> {
        if matches!(self.state, State::Shutdown | State::Failed) {
            return Err("session has ended".into());
        }
        Ok(())
    }

    pub(crate) fn require_readable(&self) -> Result<(), CoreError> {
        if self.state == State::Failed {
            return Err("session has failed".into());
        }
        Ok(())
    }

    fn configure(&mut self, host: &mut Host<'_>) -> Result<(), CoreError> {
        if !self.mode.is_valid() || !host.av.configure(self.mode) {
            self.state = State::Failed;
            return Err("host rejected the emulator AV configuration".into());
        }
        self.state = State::Running;
        Ok(())
    }

    /// Reset the machine, retaining loaded content. A terminated session must be reloaded.
    pub fn reset(&mut self) -> Result<(), CoreError> {
        self.require_active()?;
        self.with_fixed_av(|emulator| {
            emulator.reset();
            Ok(())
        })?;
        self.state = State::NeedsConfiguration;
        Ok(())
    }
}

impl<E: Emulator> Session for NativeSession<E> {
    type Error = CoreError;

    fn step(&mut self, host: &mut Host<'_>) -> Result<Step, CoreError> {
        self.step_in(host, Execution::default())
    }
}

impl<E: Emulator> NativeSession<E> {
    /// Step with explicit output and replay intent. The host owns checkpointing
    /// and must restore speculative state before continuing ordinary playback.
    pub fn step_in(
        &mut self,
        host: &mut Host<'_>,
        execution: Execution,
    ) -> Result<Step, CoreError> {
        self.step_with(host, execution, E::run_frame)
    }

    /// Run one diagnostic step with the same input, storage and lifecycle
    /// guarantees as [`Session::step`]. An observer error ends the session.
    pub fn step_observed<O: ?Sized>(
        &mut self,
        host: &mut Host<'_>,
        observer: &mut O,
    ) -> Result<Step, CoreError>
    where
        E: crate::ObservedEmulator<O>,
    {
        self.step_with(host, Execution::default(), |emu, frame| {
            emu.run_observed(frame, observer)
        })
    }

    fn prepare_video(&mut self, host: &mut Host<'_>) -> Result<Submission, CoreError> {
        let video = E::VIDEO;
        if matches!(self.selection, Selection::Pixels) {
            return Ok(Submission::Pixels(video.pixels()));
        }
        let size = self.mode.geometry;
        let generation = match host.video.graphics() {
            Some(provider) => {
                provider.prepare(self.graphics_id, video, (size.width, size.height))?
            }
            None => None,
        };
        if let Some(generation) = generation {
            if !matches!(self.selection, Selection::Hardware(last) if last == generation) {
                self.can_repeat = false;
            }
            self.selection = Selection::Hardware(generation);
            Ok(Submission::Idle)
        } else if matches!(self.selection, Selection::Unselected) && video.pixels().is_some() {
            self.selection = Selection::Pixels;
            Ok(Submission::Pixels(video.pixels()))
        } else {
            Err(format!(
                "{} requires hardware video ({:?}); no compatible graphics provider",
                E::INFO.name,
                video.apis().collect::<Vec<_>>()
            )
            .into())
        }
    }

    fn step_with(
        &mut self,
        host: &mut Host<'_>,
        execution: Execution,
        run: impl FnOnce(&mut E, &mut FrameContext<'_>) -> Result<Step, CoreError>,
    ) -> Result<Step, CoreError> {
        self.require_active()?;
        if self.state == State::NeedsConfiguration {
            self.configure(host)?;
        }

        // Preparation, execution and publication failures all terminate the load.
        self.state = State::Failed;
        self.started = true;
        let submission = self.prepare_video(host)?;
        host.input.poll();
        if !execution.video {
            // The next visible frame cannot reuse a picture we discarded.
            self.can_repeat = false;
        }
        let mut frame = FrameContext {
            execution,
            mode: &mut self.mode,
            can_repeat: &mut self.can_repeat,
            work_generation: &mut self.work_generation,
            av: host.av,
            battery: &self.battery,
            rtc: &self.rtc,
            subsystem: &self.subsystem,
            input: host.input,
            audio: host.audio,
            video: host.video,
            submission,
        };
        let result = run(&mut self.emulator, &mut frame)?;
        if self.emulator.av_info() != *frame.mode {
            return Err("core AV mode does not match the accepted configuration".into());
        }
        frame.commit()?;
        self.state = match result {
            Step::Shutdown if execution.phase == crate::ExecutionPhase::Speculative => {
                State::Running
            }
            Step::Continue => State::Running,
            Step::Shutdown => State::Shutdown,
        };
        Ok(result)
    }
}

impl<E: Emulator> SaveRam for NativeSession<E> {
    fn save_ram_size(&mut self, _: &mut Host<'_>) -> Result<usize, CoreError> {
        self.require_readable()?;
        Ok(self.battery().len())
    }

    fn read_save_ram(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.require_readable()?;
        read_memory(self.battery(), bytes, "save RAM")
    }

    fn restore_save_ram(&mut self, _: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.require_active()?;
        restore_memory(self.battery(), bytes, "save RAM")
    }
}

impl<E: Emulator> Rtc for NativeSession<E> {
    fn rtc_size(&mut self, _: &mut Host<'_>) -> Result<usize, CoreError> {
        self.require_readable()?;
        Ok(self.rtc().len())
    }

    fn read_rtc(&mut self, _: &mut Host<'_>, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.require_readable()?;
        read_memory(self.rtc(), bytes, "RTC")
    }

    fn restore_rtc(&mut self, _: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        self.require_active()?;
        restore_memory(self.rtc(), bytes, "RTC")
    }
}

fn power_on_memory(size: usize, init: impl FnOnce(&mut [u8])) -> Box<[Cell<u8>]> {
    let mut bytes = vec![0; size];
    if !bytes.is_empty() {
        init(&mut bytes);
    }
    bytes.into_iter().map(Cell::new).collect()
}

fn read_memory(memory: &[Cell<u8>], bytes: &mut [u8], name: &str) -> Result<(), CoreError> {
    if bytes.len() != memory.len() {
        return Err(format!("{name} size mismatch").into());
    }
    for (byte, cell) in bytes.iter_mut().zip(memory) {
        *byte = cell.get();
    }
    Ok(())
}

fn restore_memory(memory: &[Cell<u8>], bytes: &[u8], name: &str) -> Result<(), CoreError> {
    if bytes.len() != memory.len() {
        return Err(format!("{name} size mismatch").into());
    }
    for (cell, &byte) in memory.iter().zip(bytes) {
        cell.set(byte);
    }
    Ok(())
}

fn require_persistent_states<E: Emulator>() -> Result<(), CoreError> {
    if E::STATE_PORTABILITY == StatePortability::SameSession {
        return Err(
            "cannot persist SameSession states; use serialize/unserialize within this load".into(),
        );
    }
    Ok(())
}

impl<E: Emulator> SaveState for NativeSession<E> {
    fn capture_state(&mut self, _: &mut Host<'_>) -> Result<Vec<u8>, CoreError> {
        require_persistent_states::<E>()?;
        self.require_readable()?;
        let mut bytes = vec![0; self.state_bytes];
        self.serialize(&mut bytes)?;
        Ok(bytes)
    }

    fn restore_state(&mut self, host: &mut Host<'_>, bytes: &[u8]) -> Result<(), CoreError> {
        require_persistent_states::<E>()?;
        self.unserialize(bytes)?;
        self.configure(host)
    }
}
