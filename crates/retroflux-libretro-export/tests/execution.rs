//! Same machine under native and exported rollback, with controller-independent state.
#![allow(unsafe_code)]

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, Execution, ExecutionPhase, FrameContext,
    Geometry, LoadConfig, LoadContent, NativeSession, PixelFormat, Pixels, StateContext,
    StateSupport, Step, Throttle, ThrottleMode, Video,
};

struct Clock(u16);

impl Emulator for Clock {
    const INFO: CoreInfo = CoreInfo {
        name: "Clock",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const VIDEO: Video = Video::software(PixelFormat::Xrgb1555);
    const STATE_BYTES: usize = 2;
    const SAVE_RAM_BYTES: usize = 1;
    const RTC_BYTES: usize = 1;
    const STATE_SUPPORT: StateSupport = StateSupport::Deterministic;
    const PERFORMANCE_LEVEL: Option<u32> = Some(3);
    const ATOMIC_RESTORE: bool = true;

    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self(0x1234))
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        self.0 = 0;
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 44100.,
        }
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        LAST.set(frame.execution());
        self.0 += 1;
        frame.save_ram()[0].set(self.0 as u8);
        frame.rtc()[0].set(frame.rtc()[0].get() + 1);
        frame.message("tick", 1);
        if WRONG_FORMAT.get() {
            // Ignore the immediate error: commit must still fail this step.
            let _ = frame.present(Pixels::Rgb565(&[[self.0]]));
        } else {
            frame.present(Pixels::Xrgb1555(&[[self.0]]))?;
        }
        frame.write_audio_pairs(&[[1, -1]])?;
        Ok(if STOP.get() {
            Step::Shutdown
        } else {
            Step::Continue
        })
    }
    fn serialize_for(&self, context: StateContext, dst: &mut [u8]) -> Result<(), CoreError> {
        dst.copy_from_slice(&match context {
            StateContext::Rollback => self.0.to_be_bytes(),
            _ => self.0.to_le_bytes(),
        });
        Ok(())
    }
    fn unserialize_for(&mut self, context: StateContext, src: &[u8]) -> Result<(), CoreError> {
        if src == [255; 2] {
            return Err("invalid".into());
        }
        self.0 = match context {
            StateContext::Rollback => u16::from_be_bytes(src.try_into()?),
            _ => u16::from_le_bytes(src.try_into()?),
        };
        Ok(())
    }
}

export_core!(Clock);

thread_local! {
    static CONTEXT: Cell<u32> = const { Cell::new(sys::RETRO_SAVESTATE_CONTEXT_NORMAL) };
    static PHASE: Cell<u32> = const { Cell::new(sys::RETRO_EXECUTION_PHASE_RETAINED) };
    static MASK: Cell<u32> = const { Cell::new(3) };
    static LAST: Cell<Execution> = Cell::default();
    static VIDEO: Cell<u32> = const { Cell::new(0) };
    static AUDIO: Cell<u32> = const { Cell::new(0) };
    static MESSAGES: Cell<u32> = const { Cell::new(0) };
    static LEVEL: Cell<u32> = const { Cell::new(0) };
    static CLIENT_QUERIES: Cell<u32> = const { Cell::new(0) };
    static WRONG_FORMAT: Cell<bool> = const { Cell::new(false) };
    static STOP: Cell<bool> = const { Cell::new(false) };
    static SHUTDOWN: Cell<bool> = const { Cell::new(false) };
}

// SAFETY: these signatures match the generated symbols in this test binary.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_set_audio_sample(cb: sys::retro_audio_sample_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_run();
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, size: usize) -> bool;
    fn retro_unserialize(data: *const c_void, size: usize) -> bool;
    fn retro_unload_game();
    fn retro_deinit();
}

unsafe extern "C" fn env(cmd: u32, data: *mut c_void) -> bool {
    // SAFETY: each command receives the corresponding initialized ABI payload.
    unsafe {
        match cmd {
            sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME => return true,
            sys::RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL => LEVEL.set(data.cast::<u32>().read()),
            sys::RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT => data.cast::<u32>().write(CONTEXT.get()),
            sys::RETRO_ENVIRONMENT_GET_EXECUTION_PHASE
                if PHASE.get() == sys::RETRO_EXECUTION_PHASE_UNKNOWN =>
            {
                return false;
            }
            sys::RETRO_ENVIRONMENT_GET_EXECUTION_PHASE => data.cast::<u32>().write(PHASE.get()),
            sys::RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE => data.cast::<u32>().write(MASK.get()),
            sys::RETRO_ENVIRONMENT_GET_THROTTLE_STATE => data
                .cast::<sys::retro_throttle_state>()
                .write(sys::retro_throttle_state {
                    mode: sys::RETRO_THROTTLE_FAST_FORWARD,
                    rate: 120.0,
                }),
            sys::RETRO_ENVIRONMENT_GET_TARGET_SAMPLE_RATE => data.cast::<u32>().write(48000),
            sys::RETRO_ENVIRONMENT_GET_NETPLAY_CLIENT_INDEX => {
                CLIENT_QUERIES.set(CLIENT_QUERIES.get() + 1);
                if PHASE.get() == sys::RETRO_EXECUTION_PHASE_UNKNOWN {
                    return false;
                }
                data.cast::<u32>().write(0);
            }
            sys::RETRO_ENVIRONMENT_SET_MESSAGE => MESSAGES.set(MESSAGES.get() + 1),
            sys::RETRO_ENVIRONMENT_SHUTDOWN => SHUTDOWN.set(true),
            _ => return false,
        }
    }
    true
}

extern "C" fn poll() {}
extern "C" fn video(_: *const c_void, _: u32, _: u32, _: usize) {
    VIDEO.set(VIDEO.get() + 1);
}
extern "C" fn sample(_: i16, _: i16) {
    AUDIO.set(AUDIO.get() + 1);
}

fn capture() -> Vec<u8> {
    // SAFETY: owner-thread query on the loaded machine.
    let mut bytes = vec![0xff; unsafe { retro_serialize_size() }];
    // SAFETY: owner-thread query and disjoint output sized exactly as advertised.
    unsafe {
        assert_eq!(retro_serialize_size(), bytes.len());
        assert!(retro_serialize(bytes.as_mut_ptr().cast(), bytes.len()));
    }
    bytes
}

fn payload(state: &[u8]) -> &[u8] {
    &state[state.len() - 4..]
}

#[test]
fn rollback_restores_storage_but_disk_saves_leave_it_alone() {
    let mut native = NativeSession::<Clock>::load(Content::None).unwrap();
    let mut original = [0; 4];
    native
        .serialize_for(StateContext::Rollback, &mut original)
        .unwrap();
    assert_eq!(original, [0x12, 0x34, 0, 0]);
    native.rtc()[0].set(70);
    assert!(
        native
            .unserialize_for(StateContext::Rollback, &[255, 255, 1, 2])
            .is_err()
    );
    assert!(
        native
            .unserialize_for(StateContext::Rollback, &original[..2])
            .is_err()
    );
    assert_eq!(native.rtc()[0].get(), 70);
    assert!(!native.is_failed());

    // SAFETY: the sole exported session, static callbacks and disjoint exact-size states.
    unsafe {
        retro_set_environment(Some(env));
        retro_set_input_poll(Some(poll));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample(Some(sample));
        retro_init();
        assert!(retro_load_game(ptr::null()));
        assert_eq!(LEVEL.get(), 3);
        let contexts = [
            sys::RETRO_SAVESTATE_CONTEXT_NORMAL,
            sys::RETRO_SAVESTATE_CONTEXT_RUNAHEAD_SAME_INSTANCE,
            sys::RETRO_SAVESTATE_CONTEXT_RUNAHEAD_SAME_BINARY,
            sys::RETRO_SAVESTATE_CONTEXT_ROLLBACK_NETPLAY,
        ];
        let states = contexts.map(|context| {
            CONTEXT.set(context);
            capture()
        });
        CONTEXT.set(contexts[0]);
        let disk = &states[0];
        assert!(states.iter().all(|bytes| bytes.len() == disk.len()));
        retro_run();
        for (source, snapshot) in contexts.iter().zip(&states) {
            for dest in contexts {
                if dest != *source {
                    CONTEXT.set(dest);
                    assert!(
                        !retro_unserialize(snapshot.as_ptr().cast(), snapshot.len()),
                        "accepted context {source} as {dest}"
                    );
                    CONTEXT.set(contexts[3]);
                    assert_eq!(payload(&capture()), [0x12, 0x35, 0x35, 1]);
                }
            }
        }
        CONTEXT.set(contexts[0]);
        assert_eq!(payload(&capture()), [0x35, 0x12, 0, 0]);
        assert_eq!(payload(disk), [0x34, 0x12, 0, 0]);
        assert!(!retro_unserialize(disk.as_ptr().cast(), Clock::STATE_BYTES));
        let legacy = [0x34_u8, 0x12];
        assert!(retro_unserialize(legacy.as_ptr().cast(), legacy.len()));
        // Returning to the same point via a temporary restore also rolls
        // back storage. Ordinary rewind, as in RetroArch 1.22.2, does not.
        CONTEXT.set(contexts[1]);
        assert!(retro_unserialize(
            states[1].as_ptr().cast(),
            states[1].len()
        ));
        assert_eq!(capture(), states[1]);
        retro_run();
        CONTEXT.set(contexts[0]);
        assert!(retro_unserialize(disk.as_ptr().cast(), disk.len()));
        CONTEXT.set(sys::RETRO_SAVESTATE_CONTEXT_RUNAHEAD_SAME_BINARY);
        assert_eq!(payload(&capture()), [0x34, 0x12, 0x35, 1]);
        CONTEXT.set(sys::RETRO_SAVESTATE_CONTEXT_ROLLBACK_NETPLAY);
        assert_eq!(payload(&capture()), [0x12, 0x34, 0x35, 1]);
        assert!(!retro_unserialize(legacy.as_ptr().cast(), legacy.len()));
        assert!(!retro_unserialize(original.as_ptr().cast(), original.len()));
        let original = &states[3];
        let mut invalid = original.clone();
        invalid[8] ^= 1; // version
        assert!(!retro_unserialize(invalid.as_ptr().cast(), invalid.len()));
        invalid.clone_from(original);
        invalid[12] ^= 1; // machine size
        assert!(!retro_unserialize(invalid.as_ptr().cast(), invalid.len()));
        assert_eq!(payload(&capture()), [0x12, 0x34, 0x35, 1]);
        assert!(retro_unserialize(original.as_ptr().cast(), original.len()));
        assert_eq!(&capture(), original);
        PHASE.set(sys::RETRO_EXECUTION_PHASE_REPLAY);
        MASK.set(0);
        retro_run();
        assert_eq!(payload(&capture()), [0x12, 0x35, 0x35, 1]);
        assert_eq!(
            LAST.get(),
            Execution {
                phase: ExecutionPhase::Replay,
                audio: false,
                video: false,
                throttle: Some(Throttle {
                    mode: ThrottleMode::FastForward,
                    rate: 120.0
                }),
                target_sample_rate: Some(48000),
                netplay_client: Some(0),
            }
        );
        assert_eq!((VIDEO.get(), AUDIO.get(), MESSAGES.get()), (2, 2, 2));
        PHASE.set(sys::RETRO_EXECUTION_PHASE_SPECULATIVE);
        MASK.set(sys::RETRO_AV_ENABLE_VIDEO);
        STOP.set(true);
        retro_run();
        assert!(!SHUTDOWN.get());
        assert_eq!((VIDEO.get(), AUDIO.get(), MESSAGES.get()), (3, 2, 2));
        assert!(retro_unserialize(original.as_ptr().cast(), original.len()));
        retro_unload_game();

        // RetroArch 1.22.2 null drivers: no phase command, zero A/V mask,
        // but --max-frames still needs a refresh to advance its frame counter.
        PHASE.set(sys::RETRO_EXECUTION_PHASE_UNKNOWN);
        CLIENT_QUERIES.set(0);
        STOP.set(false);
        MASK.set(0);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        assert_eq!((VIDEO.get(), AUDIO.get()), (4, 3));
        retro_run();
        assert_eq!(CLIENT_QUERIES.get(), 1);
        retro_unload_game();

        // Suppression prevents delivery, not validation of the declared format.
        PHASE.set(sys::RETRO_EXECUTION_PHASE_REPLAY);
        WRONG_FORMAT.set(true);
        assert!(retro_load_game(ptr::null()));
        retro_run();
        assert!(!LAST.get().video);
        assert!(SHUTDOWN.get());
        assert_eq!(VIDEO.get(), 5);
        retro_unload_game();
        retro_deinit();
    }
}
