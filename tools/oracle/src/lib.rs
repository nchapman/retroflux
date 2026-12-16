//! Versioned, bounded black-box scenarios. No external binaries are needed for tests.

mod check;
pub use check::{Observations, check};

pub const SCENARIOS: [Scenario; 6] = [
    Scenario::Diagnostic,
    Scenario::Memory,
    Scenario::Path,
    Scenario::Reject,
    Scenario::Pulse,
    Scenario::PulseMemory,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Diagnostic,
    Memory,
    Path,
    Reject,
    Pulse,
    PulseMemory,
}

impl Scenario {
    pub fn name(self) -> &'static str {
        match self {
            Self::Diagnostic => "observe",
            Self::Memory => "observe-memory",
            Self::Path => "observe-path",
            Self::Reject => "observe-reject",
            Self::Pulse => "pulse",
            Self::PulseMemory => "pulse-memory",
        }
    }

    pub fn pulse(self) -> bool {
        matches!(self, Self::Pulse | Self::PulseMemory)
    }

    pub fn content(self) -> Option<(&'static str, &'static [u8])> {
        match self {
            Self::Memory | Self::Path => Some(("test.diag", b"test\0data")),
            Self::PulseMemory => Some(("start.pulse", &[13])),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend {
    Retroflux,
    RetroArch,
}

impl Frontend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Retroflux => "retroflux",
            Self::RetroArch => "retroarch",
        }
    }

    pub fn exit_code(self, scenario: Scenario) -> i32 {
        // This pinned macOS release reports rejected content through the core
        // lifecycle, not the process exit code. Never infer load success here.
        i32::from(self == Self::Retroflux && scenario == Scenario::Reject)
    }
}
