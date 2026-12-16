use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::CString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, LocalKey, ThreadId};

use retroflux_core::{Host, PixelFormat, Session, Step};
use retroflux_sdk::{AvInfo, Content, Emulator, NativeSession};

use crate::sys;

mod callbacks;
use callbacks::Callbacks;

pub enum Callback {
    Environment(sys::retro_environment_t),
    Video(sys::retro_video_refresh_t),
    Sample(sys::retro_audio_sample_t),
    Batch(sys::retro_audio_sample_batch_t),
    Poll(sys::retro_input_poll_t),
    Input(sys::retro_input_state_t),
}

struct Machine<E> {
    av: AvInfo,
    session: NativeSession<E>,
}

impl<E: Emulator> Machine<E> {
    fn load(content: Content<'_>) -> Option<Self> {
        let session = NativeSession::<E>::load(content).ok()?;
        let av = session.av_info();
        let g = av.geometry;
        if g.width == 0
            || g.height == 0
            || g.aspect_ratio.is_some_and(|v| !v.is_finite() || v <= 0.0)
            || [av.frames_per_second, av.sample_rate_hz]
                .iter()
                .any(|v| !v.is_finite() || *v <= 0.0)
        {
            return None;
        }
        Some(Self { av, session })
    }
}

pub struct State<E> {
    callbacks: Callbacks,
    initialized: bool,
    no_content: bool,
    disconnected: HashSet<u32>,
    machine: Option<Machine<E>>,
}

impl<E> Default for State<E> {
    fn default() -> Self {
        Self {
            callbacks: Callbacks::default(),
            initialized: false,
            no_content: false,
            disconnected: HashSet::new(),
            machine: None,
        }
    }
}

pub struct Export<E: 'static> {
    state: &'static LocalKey<RefCell<State<E>>>,
    format: PixelFormat,
    metadata: OnceLock<[CString; 3]>,
    owner: Mutex<Option<ThreadId>>,
    failed: AtomicBool,
}

#[derive(PartialEq)]
enum Operation {
    Register,
    Active,
    Unload,
    Deinit,
}

impl<E: Emulator> Export<E> {
    /// # Safety
    /// The TLS slot must be private to this static export so that no caller
    /// can restore stale callbacks or bypass the owner and reentry checks.
    pub const unsafe fn new(
        state: &'static LocalKey<RefCell<State<E>>>,
        format: PixelFormat,
    ) -> Self {
        Self {
            state,
            format,
            metadata: OnceLock::new(),
            owner: Mutex::new(None),
            failed: AtomicBool::new(false),
        }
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
            } else if self.failed.load(Relaxed) {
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
            self.metadata.get_or_init(|| {
                let info = E::INFO;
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
                need_fullpath: false,
                block_extract: false,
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
            state.machine.as_ref().map(|machine| machine.av)
        });
        let info = if let Some(av) = av {
            let g = av.geometry;
            sys::retro_system_av_info {
                geometry: sys::retro_game_geometry {
                    base_width: g.width,
                    base_height: g.height,
                    max_width: g.width,
                    max_height: g.height,
                    aspect_ratio: g.aspect_ratio.unwrap_or_default(),
                },
                timing: sys::retro_system_timing {
                    fps: av.frames_per_second,
                    sample_rate: av.sample_rate_hz,
                },
            }
        } else {
            // SAFETY: all fields are integer or floating point. Zero dimensions
            // signal failure rather than leaving caller memory uninitialized.
            unsafe { std::mem::zeroed() }
        };
        // SAFETY: writable per contract; no frontend memory is retained.
        unsafe { out.write(info) };
    }

    /// # Safety
    /// Registered callbacks must uphold the crate's frontend contract through deinit.
    pub unsafe fn register(&self, callback: Callback) {
        self.call(Operation::Register, |state| {
            let cb = &mut state.callbacks;
            match callback {
                Callback::Environment(env) => {
                    cb.environment = env;
                    state.no_content = E::INFO.supports_no_content && cb.support_no_game();
                }
                Callback::Video(video) => cb.video = video,
                Callback::Sample(sample) => cb.sample = sample,
                Callback::Batch(batch) => cb.batch = batch,
                Callback::Poll(poll) => cb.poll = poll,
                Callback::Input(input) => cb.input = input,
            }
        });
    }

    pub fn init(&self) {
        self.call(Operation::Register, |state| state.initialized = true);
    }

    pub fn deinit(&self) {
        self.call(Operation::Deinit, |state| drop(std::mem::take(state)));
    }

    /// # Safety
    /// `game` must be null or point to readable, aligned game info. Nonempty
    /// data must be one immutable allocation readable for `size` bytes during load.
    pub unsafe fn load(&self, game: *const sys::retro_game_info) -> bool {
        self.call(Operation::Active, |state| {
            if !state.initialized || state.machine.is_some() {
                return false;
            }
            // SAFETY: game info is readable for this call if non-null.
            let content = match unsafe { game.as_ref() } {
                None if state.no_content => Content::None,
                Some(game) if game.size == 0 => Content::Bytes(&[]),
                Some(game) if !game.data.is_null() && game.size <= isize::MAX as usize => {
                    // SAFETY: validated length and nullability; allocation and
                    // immutability guaranteed by the frontend through load.
                    Content::Bytes(unsafe {
                        std::slice::from_raw_parts(game.data.cast(), game.size)
                    })
                }
                _ => return false,
            };
            let Some(machine) = Machine::load(content) else {
                return false;
            };
            if !state.callbacks.negotiate(self.format) || self.failed.load(Relaxed) {
                return false;
            }
            state.machine = Some(machine);
            true
        })
    }

    pub fn unload(&self) {
        self.call(Operation::Unload, |state| drop(state.machine.take()));
    }

    pub fn controller(&self, port: u32, device: u32) {
        self.call(Operation::Active, |state| {
            if device == sys::RETRO_DEVICE_JOYPAD {
                state.disconnected.remove(&port);
            } else {
                state.disconnected.insert(port);
            }
        });
    }

    pub fn reset(&self) {
        self.call(Operation::Active, |state| {
            if let Some(machine) = &mut state.machine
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
            let bridge = callbacks::Bridge {
                cb: &state.callbacks,
                av: machine.av,
                format: self.format,
                disconnected: &state.disconnected,
                failed: &self.failed,
            };
            let result = machine.session.step(&mut Host {
                input: &mut &bridge,
                video: &mut &bridge,
                audio: &mut &bridge,
                av: &mut &bridge,
            });
            if !matches!(result, Ok(Step::Continue)) {
                self.failed.store(true, Relaxed);
            }
        });
    }
}
