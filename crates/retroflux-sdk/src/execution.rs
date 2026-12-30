//! Per-frame host intent and snapshot guarantees. Neither is guest input.

/// Whether this invocation can produce one-shot effects. Output is independent:
/// a speculative frame can be the one the player sees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExecutionPhase {
    #[default]
    Retained,
    /// Re-execute with corrected input, replacing the earlier state.
    Replay,
    /// The caller will discard the resulting machine state.
    Speculative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrottleMode {
    Normal,
    FrameStepping,
    FastForward,
    SlowMotion,
    Rewinding,
    Vsync,
    Unblocked,
}

/// The host's pacing target, not a clock for the guest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Throttle {
    pub mode: ThrottleMode,
    /// Target calls per second, or zero for an unspecified rate.
    pub rate: f32,
}

/// Intent for a single step. Defaults to ordinary playback with both outputs.
/// A disabled output may skip presentation, never the guest work that affects
/// future frames. Never derive machine state from timing hints or client identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Execution {
    pub phase: ExecutionPhase,
    pub audio: bool,
    pub video: bool,
    pub throttle: Option<Throttle>,
    /// Preferred host output rate in Hz, not the core's current sample rate.
    pub target_sample_rate: Option<u32>,
    /// Local client index for frontend-managed netplay; zero is the host.
    pub netplay_client: Option<u32>,
}

impl Default for Execution {
    fn default() -> Self {
        Self {
            phase: ExecutionPhase::Retained,
            audio: true,
            video: true,
            throttle: None,
            target_sample_rate: None,
            netplay_client: None,
        }
    }
}

/// Contract promised for loads with a nonzero machine state size.
/// Restores require the checkpoint's AV mode. Don't promise exact rollback
/// across mode changes: restore cannot renegotiate with the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StateSupport {
    /// Ordinary saves only. No promise of frame-exact replay.
    #[default]
    Basic,
    /// Complete local snapshots in temporary contexts. A host that uses
    /// `Normal` for rewind still leaves persistent storage untouched.
    Serialized,
    /// Also safe to replay across peers. Requires portable, deterministic states
    /// and big-endian integers in the rollback encoding. Verify before opting in.
    Deterministic,
}

/// Additional restrictions on transferring snapshots. Fixed for the core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatePortability {
    #[default]
    Portable,
    SameEndian,
    SamePlatform,
    /// All raw snapshots are local to the originating load. Persistent
    /// [`retroflux_core::SaveState`] operations and second-instance use are unavailable.
    SameSession,
}

/// How a snapshot will be used. Normal saves deliberately leave persistent
/// storage alone. Temporary snapshots of serialized and deterministic cores
/// include SDK-managed storage so resimulation starts from the same bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StateContext {
    #[default]
    Normal,
    /// Rewind or runahead within this exact instance.
    SameInstance,
    /// Runahead in another instance of the same binary.
    SameBinary,
    /// Peer rollback. No pointers; encode integers in big-endian order.
    Rollback,
}
