use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, LocalKey, ThreadId};

use retroflux_core::{Host, PixelFormat, Step};
use retroflux_sdk::{AvInfo, Content, Emulator, NativeSession, Region};

use crate::{VideoGeometry, sys};

#[cfg(feature = "oracle")]
mod oracle;

macro_rules! trace {
    ($($arg:tt)*) => {{
        #[cfg(feature = "oracle")]
        crate::ffi::oracle::append(format_args!($($arg)*));
    }};
}

mod callbacks;
mod discs;
pub use discs::DiscExport;
mod cheats;
mod execution;
mod firmware;
mod hardware;
mod memory;
mod metadata;
mod states;
mod subsystem;
use callbacks::Callbacks;

pub enum Callback {
    Environment(sys::retro_environment_t),
    Video(sys::retro_video_refresh_t),
    Sample(sys::retro_audio_sample_t),
    Batch(sys::retro_audio_sample_batch_t),
    Poll(sys::retro_input_poll_t),
    Input(sys::retro_input_state_t),
}

// Never expose a mutable C pointer into a safe emulator's shared slice.
// Pin the reported length, not the emulator's storage. Allocate only on read.
struct Observation {
    size: usize,
    snapshot: Vec<u8>,
}

impl Observation {
    fn new(
        live: Option<&retroflux_sdk::LiveMemory>,
        legacy: impl FnOnce() -> usize,
    ) -> Option<Self> {
        let size = live.map_or_else(legacy, |m| m.cells().len());
        (live.is_some() || size <= 16 * 1024 * 1024).then_some(Self {
            size,
            snapshot: Vec::new(),
        })
    }

    fn refresh(&mut self, bytes: &[u8]) -> *mut c_void {
        if self.size == 0 || bytes.len() != self.size {
            return std::ptr::null_mut();
        }
        self.snapshot.clear();
        self.snapshot.extend_from_slice(bytes);
        self.snapshot.as_mut_ptr().cast()
    }
}

enum Game<'a> {
    Memory(Content<'a>, Option<PathBuf>),
    Path(PathBuf),
    Subsystem(u32, Vec<retroflux_sdk::SubsystemInput<'a>>),
}

struct Machine<E> {
    queries: execution::Queries,
    states: states::StateFormat,
    memory_map: memory::RegisteredMap,
    system: Observation,
    video: Observation,
    av: Cell<AvInfo>,
    geometry: VideoGeometry,
    last_pitch: Cell<Option<usize>>,
    session: NativeSession<E>,
    #[cfg(feature = "oracle")]
    frame: u64,
}

impl<E: Emulator> Machine<E> {
    fn load(content: Game<'_>, callbacks: &Callbacks, geometry: VideoGeometry) -> Option<Self> {
        let mut choices = Vec::new();
        callbacks
            .read_options::<E>(|option, value| {
                choices.push((option.key, value));
                Ok(())
            })
            .ok()?;
        let session = callbacks.load_session::<E>(content, &choices)?;
        let av = session.av_info();
        let Some(geometry) = geometry.scaled(session.video_scale()) else {
            callbacks.report("video scale exceeds export limits");
            return None;
        };
        if !geometry.accepts(av) {
            callbacks.report("initial AV mode exceeds exported geometry");
            return None;
        }
        let memory_map = memory::RegisteredMap::new(&session)?;
        let layout = memory_map.layout();
        Some(Self {
            system: Observation::new(layout.system.as_ref(), || session.system_ram().len())?,
            video: Observation::new(layout.video.as_ref(), || session.video_ram().len())?,
            av: Cell::new(av),
            geometry,
            memory_map,
            queries: execution::Queries::default(),
            states: states::StateFormat::default(),
            last_pitch: Cell::new(None),
            session,
            #[cfg(feature = "oracle")]
            frame: 0,
        })
    }
}

pub struct State<E> {
    callbacks: Callbacks,
    initialized: bool,
    initial_disc: Option<(u32, String)>,
    no_content: bool,
    disconnected: HashSet<u32>,
    subclasses: BTreeMap<u32, u8>,
    controllers: Option<metadata::ControllerChoices>,
    subsystems: subsystem::Table,
    machine: Option<Machine<E>>,
    // Frontends may unload the machine before destroying the context.
    hardware: Option<hardware::Hardware>,
}

impl<E> Default for State<E> {
    fn default() -> Self {
        Self {
            callbacks: Callbacks::default(),
            initialized: false,
            initial_disc: None,
            no_content: false,
            disconnected: HashSet::new(),
            subclasses: BTreeMap::new(),
            controllers: None,
            subsystems: subsystem::Table::default(),
            machine: None,
            hardware: None,
        }
    }
}

pub struct Export<E: 'static> {
    state: &'static LocalKey<RefCell<State<E>>>,
    format: Option<PixelFormat>,
    reset_context: extern "C" fn(),
    destroy_context: extern "C" fn(),
    revoked: AtomicBool,
    geometry: VideoGeometry,
    metadata: OnceLock<[CString; 3]>,
    owner: Mutex<Option<ThreadId>>,
    failed: AtomicBool,
}

#[derive(PartialEq)]
enum Operation {
    Register,
    Active,
    Context,
    Unload,
    Deinit,
}

impl<E: Emulator> Export<E> {
    /// # Safety
    /// The TLS slot must be private to this static export so that no caller
    /// can restore stale callbacks or bypass the owner and reentry checks.
    pub const unsafe fn new(
        state: &'static LocalKey<RefCell<State<E>>>,
        format: Option<PixelFormat>,
        reset_context: extern "C" fn(),
        destroy_context: extern "C" fn(),
    ) -> Self {
        let format = match (format, E::VIDEO.pixels()) {
            (Some(explicit), Some(declared)) => {
                assert!(
                    explicit as u8 == declared as u8,
                    "conflicting exported pixel format"
                );
                Some(declared)
            }
            (Some(format), None) => {
                assert!(
                    !E::VIDEO.hardware(),
                    "cannot add an undeclared pixel fallback"
                );
                Some(format)
            }
            (None, declared) => {
                assert!(
                    declared.is_some() || E::VIDEO.hardware(),
                    "missing exported video format"
                );
                declared
            }
        };
        Self {
            state,
            format,
            reset_context,
            destroy_context,
            revoked: AtomicBool::new(false),
            geometry: VideoGeometry::EXACT,
            metadata: OnceLock::new(),
            owner: Mutex::new(None),
            failed: AtomicBool::new(false),
        }
    }

    pub const fn with_geometry(mut self, geometry: VideoGeometry) -> Self {
        self.geometry = geometry;
        self
    }

    fn contain<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        catch_unwind(AssertUnwindSafe(f))
            .map_err(|payload| {
                // Even dropping a custom panic payload can panic again.
                std::mem::forget(payload);
                self.failed.store(true, Relaxed);
            })
            .ok()
    }

    fn call<R: Default>(&self, op: Operation, f: impl FnOnce(&mut State<E>) -> R) -> R {
        self.contain(|| {
            // Never block in a callback. Only the owner can reach the TLS slot,
            // and no nested call can borrow it while a step is in progress.
            let Ok(mut owner) = self.owner.try_lock() else {
                self.failed.store(true, Relaxed);
                return R::default();
            };
            let id = thread::current().id();
            match *owner {
                None if op == Operation::Register => *owner = Some(id),
                None => return R::default(),
                Some(other) if other != id => {
                    self.failed.store(true, Relaxed);
                    return R::default();
                }
                _ => {}
            }
            let result = self.contain(|| {
                self.state.with_borrow_mut(|state| {
                    if self.failed.load(Relaxed)
                        && matches!(op, Operation::Active | Operation::Register)
                    {
                        return R::default();
                    }
                    f(state)
                })
            });
            if op == Operation::Deinit {
                *owner = None;
                self.failed.store(false, Relaxed);
            } else if op != Operation::Context && self.failed.load(Relaxed) {
                // Never request shutdown from inside a frontend driver callback.
                self.state
                    .with_borrow_mut(|state| state.callbacks.shutdown());
                return R::default();
            }
            result.unwrap_or_default()
        })
        .unwrap_or_default()
    }

    /// # Safety
    /// `out` must be null or writable for one aligned system info struct.
    pub unsafe fn system_info(&'static self, out: *mut sys::retro_system_info) {
        if out.is_null() {
            return;
        }
        let strings = self.contain(|| {
            trace!("metadata");
            self.metadata.get_or_init(|| {
                let info = E::INFO;
                if info.validate().is_err() {
                    return std::array::from_fn(|_| CString::default());
                }
                [
                    CString::new(info.name).expect("NUL in core name"),
                    CString::new(info.version).expect("NUL in core version"),
                    CString::new(info.extensions.join("|")).expect("NUL in extensions"),
                ]
            })
        });
        let [name, version, extensions] = strings.map_or([c"".as_ptr(); 3], |[n, v, e]| {
            [n.as_ptr(), v.as_ptr(), e.as_ptr()]
        });
        // SAFETY: writable per contract; the static export owns all strings.
        unsafe {
            out.write(sys::retro_system_info {
                library_name: name,
                library_version: version,
                valid_extensions: extensions,
                need_fullpath: E::NEED_FULLPATH,
                block_extract: E::BLOCK_EXTRACT,
            })
        };
    }

    /// # Safety
    /// `out` must be null or writable for one aligned AV info struct.
    pub unsafe fn av_info(&self, out: *mut sys::retro_system_av_info) {
        if out.is_null() {
            return;
        }
        let av = self.call(Operation::Active, |state| {
            let machine = state.machine.as_ref()?;
            Some(crate::geometry::system_av_info(
                machine.geometry,
                machine.av.get(),
            ))
        });
        // SAFETY: all fields are integer or floating point. Zero dimensions
        // signal failure rather than leaving caller memory uninitialized.
        let info = av.unwrap_or_else(|| unsafe { std::mem::zeroed() });
        trace!(
            "av width={} height={} max_width={} max_height={} aspect={} fps={} rate={}",
            info.geometry.base_width,
            info.geometry.base_height,
            info.geometry.max_width,
            info.geometry.max_height,
            info.geometry.aspect_ratio,
            info.timing.fps,
            info.timing.sample_rate,
        );
        // SAFETY: writable per contract; no frontend memory is retained.
        unsafe { out.write(info) };
    }

    /// # Safety
    /// Registered callbacks must uphold the crate's frontend contract through deinit.
    pub unsafe fn register(&self, callback: Callback) {
        // RetroArch may probe and restore the environment synchronously
        // during SET_SYSTEM_AV_INFO. Answer only its static no-content query;
        // never borrow the live state or retain the temporary callback.
        if let Callback::Environment(Some(env)) = callback
            && self.during_update(|update| {
                if !update.probe {
                    return false;
                }
                if E::INFO.supports_no_content {
                    Callbacks::support_no_game(Some(env));
                }
                true
            })
        {
            return;
        }
        self.call(Operation::Register, |state| {
            let cb = &mut state.callbacks;
            match callback {
                Callback::Environment(env) => {
                    trace!("environment");
                    cb.release_rumble();
                    cb.environment = env;
                    cb.bitmasks.take();
                    if let Err(error) = retroflux_sdk::validate_declarations::<E>() {
                        cb.report(&error.to_string());
                        return;
                    }
                    state.no_content =
                        E::INFO.supports_no_content && Callbacks::support_no_game(env);
                    state.subsystems.register(cb, E::SUBSYSTEMS);
                    let registration = metadata::register::<E>(env);
                    if registration != metadata::Registration::Skip {
                        cb.register_options(
                            E::OPTIONS,
                            registration == metadata::Registration::Modern,
                        );
                    }
                }
                Callback::Video(video) => {
                    trace!("register callback=video");
                    cb.video = video;
                }
                Callback::Sample(sample) => {
                    trace!("register callback=sample");
                    cb.sample = sample;
                }
                Callback::Batch(batch) => {
                    trace!("register callback=batch");
                    cb.batch = batch;
                }
                Callback::Poll(poll) => {
                    trace!("register callback=poll");
                    cb.poll = poll;
                }
                Callback::Input(input) => {
                    trace!("register callback=input");
                    cb.input = input;
                }
            }
        });
    }

    pub fn init<D: DiscExport<Core = E>>(&self) {
        self.call(Operation::Register, |state| {
            trace!("init");
            if retroflux_sdk::validate_declarations::<E>().is_err() {
                return;
            }
            state.initialized = true;
            if let Some(level) = E::PERFORMANCE_LEVEL {
                state.callbacks.performance_level(level);
            }
            if E::DISC_CONTROL != retroflux_sdk::DiscControl::None {
                discs::register::<D>(state.callbacks.environment);
            }
        });
    }

    pub fn deinit(&self) {
        self.call(Operation::Deinit, |state| {
            trace!("deinit");
            state.callbacks.release_rumble();
            drop(std::mem::take(state));
        });
    }

    /// # Safety
    /// `game` must be null or point to readable, aligned game info. A non-null
    /// path must be a live C string. Outside full-path mode, nonempty data
    /// must be one immutable allocation readable for `size` bytes during load.
    /// For a subsystem supply the declared count of entries under the same
    /// rules per slot, with zeroed entries for absent optional slots.
    pub unsafe fn load(
        &self,
        game: *const sys::retro_game_info,
        special: Option<(u32, usize)>,
    ) -> bool {
        trace!("load");
        let loaded = self.call(Operation::Active, |state| {
            if !state.initialized || state.machine.is_some() || state.hardware.is_some() {
                return false;
            }
            let initial_disc = state.initial_disc.take();
            let content = if let Some((id, count)) = special {
                // SAFETY: caller supplies the array and per-slot content above.
                let Some(content) = (unsafe { subsystem::decode::<E>(id, game, count) }) else {
                    return false;
                };
                content
            } else {
                // SAFETY: game info is readable for this call if non-null.
                match unsafe { game.as_ref() } {
                    None if state.no_content => Game::Memory(Content::None, None),
                    Some(game) if E::NEED_FULLPATH => {
                        // Libretro leaves data and size invalid in this mode. Copy
                        // the path before making any further frontend callbacks.
                        if game.path.is_null() {
                            return false;
                        }
                        // SAFETY: non-null path is a live C string per load contract.
                        let Ok(path) = unsafe { CStr::from_ptr(game.path) }.to_str() else {
                            return false;
                        };
                        Game::Path(path.into())
                    }
                    Some(game) => {
                        let bytes = if game.size == 0 {
                            &[][..]
                        } else if game.data.is_null() || game.size > isize::MAX as usize {
                            return false;
                        } else {
                            // SAFETY: validated length and nullability; allocation and
                            // immutability guaranteed by the frontend through load.
                            unsafe { std::slice::from_raw_parts(game.data.cast(), game.size) }
                        };
                        // Copy the optional path before any frontend callbacks. A
                        // missing or invalid hint does not invalidate the bytes.
                        let path = if !game.path.is_null()
                            && E::FIRMWARE.iter().any(|f| f.beside_content)
                        {
                            // SAFETY: non-null path is a live C string per load contract.
                            unsafe { CStr::from_ptr(game.path) }
                                .to_str()
                                .ok()
                                .map(PathBuf::from)
                        } else {
                            None
                        };
                        Game::Memory(Content::Bytes(bytes), path)
                    }
                    _ => return false,
                }
            };
            let Some(mut machine) = Machine::load(content, &state.callbacks, self.geometry) else {
                return false;
            };
            if let Some((index, path)) = initial_disc
                && machine.session.disc_drive().is_some()
                && machine.session.set_initial_disc(index, &path).is_err()
            {
                return false;
            }
            let hardware = machine.session.wants_hardware();
            if !hardware && !self.format.is_some_and(|f| state.callbacks.negotiate(f)) {
                state
                    .callbacks
                    .report("frontend rejected the software pixel format");
                return false;
            }
            if self.failed.load(Relaxed) {
                return false;
            }
            let choices = machine.session.joypad_subclasses();
            if let Some(controllers) =
                metadata::register_controllers::<E>(state.callbacks.environment, choices)
            {
                state.controllers = Some(controllers);
            }
            for (&port, &id) in &state.subclasses {
                if usize::from(id) < choices.len() {
                    let _ = machine.session.set_joypad_subclass(port, Some(id));
                    if machine.session.is_failed() {
                        return false;
                    }
                }
            }
            if self.failed.load(Relaxed) {
                return false;
            }
            machine.states = state.callbacks.register_states(&machine.session);
            state.callbacks.negotiate_rumble();
            if self.failed.load(Relaxed) {
                state.callbacks.release_rumble();
                return false;
            }
            // Commit last: a successful SET_HW_RENDER cannot be rolled back.
            if hardware {
                state.hardware = hardware::Hardware::negotiate(
                    E::VIDEO,
                    machine.session.graphics_id(),
                    &state.callbacks,
                    self.reset_context,
                    self.destroy_context,
                    &self.failed,
                );
                if state.hardware.is_none()
                    && (self.failed.load(Relaxed)
                        || !self.format.is_some_and(|f| state.callbacks.negotiate(f)))
                {
                    state.callbacks.report(&format!(
                        "video: no compatible frontend output for {:?} (pixel fallback: {:?})",
                        E::VIDEO.apis().collect::<Vec<_>>(),
                        self.format
                    ));
                    state.callbacks.release_rumble();
                    return false;
                }
            }
            machine.memory_map.register(state.callbacks.environment);
            // Re-probe lazily: the next game may have a different input backend.
            state.callbacks.bitmasks.take();
            state.machine = Some(machine);
            true
        });
        trace!(
            "content mode={} loaded={loaded}",
            if special.is_some() {
                "subsystem"
            } else if game.is_null() {
                "none"
            } else if E::NEED_FULLPATH {
                "path"
            } else {
                "memory"
            }
        );
        loaded
    }

    pub fn unload(&self) {
        self.call(Operation::Unload, |state| {
            trace!("unload");
            state.initial_disc = None;
            state.callbacks.release_rumble();
            drop(state.machine.take());
            if state.hardware.as_ref().is_some_and(|hw| !hw.attached()) {
                state.hardware = None;
            }
        });
    }

    fn during_update(&self, f: impl FnOnce(&mut callbacks::AvUpdate) -> bool) -> bool {
        // Only this export on the calling thread may use the borrowed binding.
        // Close the exception during the probe or device callback itself.
        callbacks::AV_UPDATE
            .try_with(|slot| {
                let Some(mut update) = slot.take() else {
                    return false;
                };
                let handled = std::ptr::eq(update.owner, &self.failed)
                    && self.contain(|| f(&mut update)).unwrap_or(true);
                slot.set(Some(update));
                handled
            })
            .unwrap_or(false)
    }

    fn reset_hardware(&self, hw: &mut hardware::Hardware, cb: &Callbacks) {
        hw.abandon();
        if self.failed.load(Relaxed) {
            return;
        }
        self.revoked.store(false, Relaxed);
        if let Err(error) = hw.reset(E::VIDEO, cb) {
            self.failed.store(true, Relaxed);
            eprintln!("video: {:?} context reset failed: {error}", hw.api);
        }
    }

    pub fn context_reset(&self) {
        // Invalidate even on a rejected reentrant or wrong-thread notification:
        // a later destroy must never free old names on a replacement context.
        self.revoked.store(true, Relaxed);
        if self.during_update(|update| update.context(|hw, cb| self.reset_hardware(hw, cb))) {
            return;
        }
        self.call(Operation::Context, |state| {
            let Some(hw) = state.hardware.as_mut() else {
                return;
            };
            let Some(machine) = state.machine.as_ref() else {
                hw.abandon();
                return;
            };
            machine.last_pitch.set(None);
            self.reset_hardware(hw, &state.callbacks);
        });
    }

    pub fn context_destroy(&self) {
        let revoked = self.revoked.swap(true, Relaxed);
        let destroy = |hw: &mut hardware::Hardware| {
            if revoked {
                hw.abandon();
            } else if let Err(error) = hw.destroy() {
                self.failed.store(true, Relaxed);
                eprintln!("video: {:?} context destroy failed: {error}", hw.api);
            }
        };
        if self.during_update(|update| update.context(|hw, _| destroy(hw))) {
            return;
        }
        self.call(Operation::Context, |state| {
            let Some(hw) = state.hardware.as_mut() else {
                return;
            };
            destroy(hw);
            if let Some(machine) = &state.machine {
                machine.last_pitch.set(None);
            } else {
                state.hardware = None;
            }
        });
    }

    pub fn region(&self) -> u32 {
        self.call(Operation::Active, |state| match &state.machine {
            Some(machine) if machine.session.region() == Region::Pal => sys::RETRO_REGION_PAL,
            _ => sys::RETRO_REGION_NTSC,
        })
    }

    pub fn memory_size(&self, id: u32) -> usize {
        self.call(Operation::Active, |state| {
            let Some(machine) = &state.machine else {
                return 0;
            };
            match id {
                sys::RETRO_MEMORY_SYSTEM_RAM => machine.system.size,
                sys::RETRO_MEMORY_VIDEO_RAM => machine.video.size,
                sys::RETRO_MEMORY_SAVE_RAM => machine.session.battery().len(),
                sys::RETRO_MEMORY_RTC => machine.session.rtc().len(),
                _ => subsystem::memory(&machine.session, id).len(),
            }
        })
    }

    pub fn memory_data(&self, id: u32) -> *mut c_void {
        self.call(Operation::Active, |state| {
            let Some(machine) = &mut state.machine else {
                return Default::default();
            };
            let ram = match id {
                sys::RETRO_MEMORY_SYSTEM_RAM => {
                    let Some(live) = &machine.memory_map.layout().system else {
                        return machine.system.refresh(machine.session.system_ram());
                    };
                    live.cells()
                }
                sys::RETRO_MEMORY_VIDEO_RAM => {
                    let Some(live) = &machine.memory_map.layout().video else {
                        return machine.video.refresh(machine.session.video_ram());
                    };
                    live.cells()
                }
                sys::RETRO_MEMORY_SAVE_RAM => machine.session.battery(),
                sys::RETRO_MEMORY_RTC => machine.session.rtc(),
                _ => subsystem::memory(&machine.session, id),
            };
            if ram.is_empty() {
                return Default::default();
            }
            // Cell<u8> has u8 layout. The SDK keeps the allocation stable and
            // only borrows it shared; the frontend writes only between calls.
            ram.as_ptr().cast_mut().cast()
        })
    }

    pub fn serialize_size(&self) -> usize {
        self.call(Operation::Active, |state| {
            state
                .machine
                .as_ref()
                .map_or(0, |machine| machine.states.capacity)
        })
    }

    /// # Safety
    /// Non-null `data` must be exclusively writable for `len` bytes in a
    /// single allocation, disjoint from core storage.
    pub unsafe fn serialize(&self, data: *mut c_void, len: usize) -> bool {
        self.call(Operation::Active, |state| {
            let Some(machine) = &mut state.machine else {
                return false;
            };
            let size = machine.states.capacity;
            if data.is_null() || size == 0 || len < size || len > isize::MAX as usize {
                return false;
            }
            // SAFETY: the checked output range is exclusive per contract. C may
            // supply uninitialized memory, so initialize it before borrowing.
            let bytes = unsafe {
                data.cast::<u8>().write_bytes(0, size);
                std::slice::from_raw_parts_mut(data.cast(), size)
            };
            let context = machine.queries.state_context(&state.callbacks);
            let used = machine.session.state_bytes_for(context);
            let Some(payload) = machine.states.output(context, bytes) else {
                return false;
            };
            used != 0
                && machine
                    .session
                    .serialize_for(context, &mut payload[..used])
                    .is_ok()
        })
    }

    /// # Safety
    /// Non-null `data` must be immutable and readable for `len` bytes in a
    /// single allocation, disjoint from core storage.
    pub unsafe fn unserialize(&self, data: *const c_void, len: usize) -> bool {
        self.call(Operation::Active, |state| {
            let Some(machine) = &mut state.machine else {
                return false;
            };
            if data.is_null() || machine.states.capacity == 0 || machine.session.is_shutdown() {
                return false;
            }
            let context = machine.queries.state_context(&state.callbacks);
            let used = machine.session.state_bytes_for(context);
            if used == 0 || !machine.states.accepts_size(len) {
                return false;
            }
            // SAFETY: checked length, byte alignment, immutable per contract.
            let bytes = unsafe { std::slice::from_raw_parts(data.cast(), len) };
            let Some(payload) = machine.states.input(context, bytes) else {
                return false;
            };
            if machine
                .session
                .unserialize_for(context, &payload[..used])
                .is_err()
            {
                if machine.session.is_failed() {
                    self.failed.store(true, Relaxed);
                }
                return false;
            }
            if context == retroflux_sdk::StateContext::Normal {
                state.callbacks.stop_rumble(None);
            }
            true
        })
    }

    pub fn controller(&self, port: u32, device: u32) {
        self.call(Operation::Active, |state| {
            trace!("controller port={port} device={device}");
            let base = device & sys::RETRO_DEVICE_MASK;
            let subclass = (device >> 8)
                .checked_sub(1)
                .filter(|_| {
                    base == sys::RETRO_DEVICE_JOYPAD
                        && E::INPUT_DESCRIPTORS.iter().any(|input| {
                            input.port == port
                                && input.control.device == retroflux_sdk::Device::Joypad
                        })
                })
                .and_then(|id| u8::try_from(id).ok());
            if let Some(id) = subclass {
                state.subclasses.insert(port, id);
            } else {
                state.subclasses.remove(&port);
            }
            if let Some(machine) = &mut state.machine {
                let choices = machine.session.joypad_subclasses();
                if !choices.is_empty() && !machine.session.is_shutdown() {
                    let id = subclass.filter(|&id| usize::from(id) < choices.len());
                    let _ = machine.session.set_joypad_subclass(port, id);
                    if machine.session.is_failed() {
                        self.failed.store(true, Relaxed);
                    }
                }
            }
            if base != sys::RETRO_DEVICE_NONE {
                state.disconnected.remove(&port);
            } else {
                state.disconnected.insert(port);
                state.callbacks.stop_rumble(Some(port));
            }
        });
    }

    pub fn reset(&self) {
        self.call(Operation::Active, |state| {
            trace!("reset");
            state.callbacks.stop_rumble(None);
            if let Some(machine) = &mut state.machine
                && !machine.session.is_shutdown()
                && machine.session.reset().is_err()
            {
                self.failed.store(true, Relaxed);
            }
        });
    }

    pub fn run(&self) {
        self.call(Operation::Active, |state| {
            let Some(machine) = &mut state.machine else {
                return;
            };
            if machine.session.is_shutdown() {
                return;
            }
            #[cfg(feature = "oracle")]
            {
                trace!("run frame={}", machine.frame);
                machine.frame = machine.frame.wrapping_add(1);
            }
            if state.callbacks.options_updated()
                && state
                    .callbacks
                    .read_options::<E>(|option, value| {
                        if option.startup_only {
                            return Ok(());
                        }
                        machine.session.set_option(option.key, value)
                    })
                    .is_err()
            {
                self.failed.store(true, Relaxed);
            }
            if self.failed.load(Relaxed) {
                return;
            }
            let execution = machine.queries.frame::<E>(&state.callbacks);
            if self.failed.load(Relaxed) {
                return;
            }
            let bridge = callbacks::Bridge {
                cb: &state.callbacks,
                hardware: RefCell::new(&mut state.hardware),
                interrupted: Cell::new(false),
                av: &machine.av,
                geometry: machine.geometry,
                last_pitch: &machine.last_pitch,
                can_dupe: Default::default(),
                format: self.format,
                disconnected: &state.disconnected,
                failed: &self.failed,
            };
            let result = machine.session.step_in(
                &mut Host {
                    input: &mut &bridge,
                    video: &mut callbacks::VideoBridge {
                        bridge: &bridge,
                        pending: None,
                    },
                    audio: &mut &bridge,
                    av: &mut &bridge,
                },
                execution,
            );
            match result {
                Ok(Step::Continue) => {}
                Ok(Step::Shutdown) if !machine.session.is_shutdown() => {}
                // The frontend still needs save RAM and state before unload.
                Ok(Step::Shutdown) => state.callbacks.shutdown(),
                Err(error) => {
                    self.failed.store(true, Relaxed);
                    state.callbacks.step_failed();
                    if let Some(hw) = &state.hardware {
                        eprintln!("video: {:?} frame failed: {error}", hw.api);
                    } else {
                        eprintln!("emulator step failed: {error}");
                    }
                }
            }
        });
    }
}
