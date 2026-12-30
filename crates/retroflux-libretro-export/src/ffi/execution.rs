//! Translate host intent at the ABI boundary. A phase is not an A/V mask.
use retroflux_sdk::{
    Emulator, Execution, ExecutionPhase, NativeSession, StateContext, StatePortability,
    StateSupport, Throttle, ThrottleMode,
};

use super::{Callbacks, sys};

#[derive(Default)]
pub(super) struct Queries {
    // Older RetroArch versions log every unknown command. Probe once per load.
    no_phase: bool,
    no_av: bool,
    no_throttle: bool,
    no_legacy_client: bool,
    rollback_seen: bool,
}

impl Queries {
    pub fn frame<E: Emulator>(&mut self, cb: &Callbacks) -> Execution {
        let mut execution = Execution::default();
        let Some(env) = cb.environment else {
            return execution;
        };
        // SAFETY: each synchronous query receives its named, initialized ABI
        // output. A frontend may leave garbage on rejection; ignore that value.
        unsafe {
            if !self.no_phase {
                let mut phase = sys::RETRO_EXECUTION_PHASE_UNKNOWN;
                self.no_phase = !env(
                    sys::RETRO_ENVIRONMENT_GET_EXECUTION_PHASE,
                    (&raw mut phase).cast(),
                );
                if !self.no_phase {
                    execution.phase = match phase {
                        sys::RETRO_EXECUTION_PHASE_REPLAY => ExecutionPhase::Replay,
                        sys::RETRO_EXECUTION_PHASE_SPECULATIVE => ExecutionPhase::Speculative,
                        _ => ExecutionPhase::Retained,
                    };
                }
            }
            if !self.no_av {
                let mut mask = sys::RETRO_AV_ENABLE_VIDEO | sys::RETRO_AV_ENABLE_AUDIO;
                self.no_av = !env(
                    sys::RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE,
                    (&raw mut mask).cast(),
                );
                if !self.no_av {
                    // A/V bits are permission to skip, not a prohibition. RetroArch
                    // 1.22.2's null driver clears VIDEO even though --max-frames
                    // counts refreshes. Without phase information keep forwarding
                    // headless frames; the host discards unwanted submissions.
                    let headless = self.no_phase && mask & sys::RETRO_AV_ENABLE_VIDEO == 0;
                    execution.video = headless || mask & sys::RETRO_AV_ENABLE_VIDEO != 0;
                    execution.audio = (headless || mask & sys::RETRO_AV_ENABLE_AUDIO != 0)
                        && mask & sys::RETRO_AV_ENABLE_HARD_DISABLE_AUDIO == 0;
                }
            }
            if !self.no_throttle {
                let mut throttle = sys::retro_throttle_state { mode: 0, rate: 0.0 };
                self.no_throttle = !env(
                    sys::RETRO_ENVIRONMENT_GET_THROTTLE_STATE,
                    (&raw mut throttle).cast(),
                );
                if !self.no_throttle {
                    execution.throttle = decode_throttle(throttle);
                }
            }
            // Unlike interface support, a rate or peer may become available later.
            let mut hz = 0u32;
            if env(
                sys::RETRO_ENVIRONMENT_GET_TARGET_SAMPLE_RATE,
                (&raw mut hz).cast(),
            ) && hz != 0
            {
                execution.target_sample_rate = Some(hz);
            }
            let mut index = 0u32;
            if E::STATE_SUPPORT == StateSupport::Deterministic && !self.no_legacy_client {
                if env(
                    sys::RETRO_ENVIRONMENT_GET_NETPLAY_CLIENT_INDEX,
                    (&raw mut index).cast(),
                ) {
                    execution.netplay_client = Some(index);
                } else if self.no_phase {
                    // 1.22.2 logs both commands as unsupported on every query.
                    self.no_legacy_client = true;
                }
            }
        }
        execution
    }
}

fn decode_throttle(value: sys::retro_throttle_state) -> Option<Throttle> {
    let mode = match value.mode {
        sys::RETRO_THROTTLE_NONE => ThrottleMode::Normal,
        sys::RETRO_THROTTLE_FRAME_STEPPING => ThrottleMode::FrameStepping,
        sys::RETRO_THROTTLE_FAST_FORWARD => ThrottleMode::FastForward,
        sys::RETRO_THROTTLE_SLOW_MOTION => ThrottleMode::SlowMotion,
        sys::RETRO_THROTTLE_REWINDING => ThrottleMode::Rewinding,
        sys::RETRO_THROTTLE_VSYNC => ThrottleMode::Vsync,
        sys::RETRO_THROTTLE_UNBLOCKED => ThrottleMode::Unblocked,
        _ => return None,
    };
    let rate = value.rate;
    (rate.is_finite() && rate >= 0.0).then_some(Throttle { mode, rate })
}

impl Queries {
    pub fn state_context(&mut self, cb: &Callbacks) -> StateContext {
        let mut context = sys::RETRO_SAVESTATE_CONTEXT_NORMAL;
        let Some(env) = cb.environment else {
            return StateContext::Normal;
        };
        // SAFETY: the command writes one retro_savestate_context synchronously.
        if !unsafe {
            env(
                sys::RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT,
                (&raw mut context).cast(),
            )
        } {
            return StateContext::Normal;
        }
        match context {
            sys::RETRO_SAVESTATE_CONTEXT_RUNAHEAD_SAME_INSTANCE => StateContext::SameInstance,
            sys::RETRO_SAVESTATE_CONTEXT_RUNAHEAD_SAME_BINARY => StateContext::SameBinary,
            sys::RETRO_SAVESTATE_CONTEXT_ROLLBACK_NETPLAY => {
                // A host can start netplay after loading the game.
                if !self.rollback_seen {
                    self.rollback_seen = true;
                    self.no_legacy_client = false;
                }
                StateContext::Rollback
            }
            _ => StateContext::Normal,
        }
    }
}

impl Callbacks {
    /// libretro.h forbids retro_serialize_size from growing during a load.
    /// Reserve the complete temporary layout even for disk saves (zero padding).
    pub fn register_states<E: Emulator>(&self, session: &NativeSession<E>) -> usize {
        let size = session.state_bytes();
        if size == 0 {
            return 0;
        }
        let mut restrictions = match E::STATE_PORTABILITY {
            StatePortability::Portable => 0,
            StatePortability::SameSession => sys::RETRO_SERIALIZATION_QUIRK_SINGLE_SESSION,
            StatePortability::SameEndian => sys::RETRO_SERIALIZATION_QUIRK_ENDIAN_DEPENDENT,
            StatePortability::SamePlatform => sys::RETRO_SERIALIZATION_QUIRK_PLATFORM_DEPENDENT,
        };
        let complete = session.state_bytes_for(StateContext::SameInstance);
        if complete == 0 {
            restrictions |= sys::RETRO_SERIALIZATION_QUIRK_INCOMPLETE;
        }
        if restrictions != 0 {
            let mut flags = u64::from(restrictions);
            let accepted = self.environment.is_some_and(|env| {
                // SAFETY: SET_SERIALIZATION_QUIRKS accepts an in/out uint64_t.
                unsafe {
                    env(
                        sys::RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS,
                        (&raw mut flags).cast(),
                    )
                }
            });
            // An unaware host must never persist a session-local snapshot.
            if E::STATE_PORTABILITY == StatePortability::SameSession
                && (!accepted
                    || flags & u64::from(sys::RETRO_SERIALIZATION_QUIRK_SINGLE_SESSION) == 0)
            {
                return 0;
            }
        }
        size.max(complete)
    }

    pub fn performance_level(&self, mut level: u32) {
        if let Some(env) = self.environment {
            // SAFETY: SET_PERFORMANCE_LEVEL reads one unsigned integer.
            unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_PERFORMANCE_LEVEL,
                    (&raw mut level).cast(),
                )
            };
        }
    }
}
