//! Explicit provenance is local to one actor and one recording. An activity
//! can be an instruction, a peripheral transfer, or an asynchronous operation.
//! Never assign an effect to the closest instruction by temporal proximity.
use crate::timeline::Physical;
use serde::{Deserialize, Serialize};

/// Optional disassembly support for tools. The caller provides already captured
/// bytes (not live reads) and port-specific mode/flags. A partial capture or
/// insufficient context can make decoding impossible.
pub trait Decoder {
    type Context: ?Sized;
    /// Return `None` for incomplete bytes or context. The returned instruction
    /// length must not exceed `bytes.len()`.
    fn decode(
        &self,
        space: &str,
        pc: u64,
        bytes: &[u8],
        context: &Self::Context,
    ) -> Option<Decoded>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub length: std::num::NonZeroUsize,
    pub mnemonic: String,
    pub operands: String,
    pub flow: Flow,
}

/// Static classification, not evidence that a branch actually transferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Sequential,
    Branch,
    Call,
    Return,
    Trap,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    Blocked,
    Redirected,
    Deferred,
    Unknown,
}

/// Diagnostic details tied to an explicitly identified activity. A window
/// may start or finish in the middle of the activity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// The captured address of the instruction, not a prediction of its end.
    Begin { space: String, pc: u64 },
    /// Captured instruction bytes in execution order, if available.
    Retire { bytes: Option<Vec<u8>> },
    /// The transaction's disposition is separate from any storage effect.
    Write {
        space: String,
        address: u64,
        value: u8,
        outcome: Outcome,
    },
    /// Observed storage transition; not a memory-mapped register command.
    Mutation {
        location: Physical,
        before: u8,
        after: u8,
    },
}

impl Action {
    pub(crate) fn valid(&self) -> bool {
        use crate::timeline::label;
        match self {
            Self::Begin { space, .. } | Self::Write { space, .. } => label(space),
            Self::Retire { bytes } => bytes
                .as_ref()
                .is_none_or(|data| (1..=128).contains(&data.len())),
            Self::Mutation {
                location,
                before,
                after,
            } => label(&location.region) && before != after,
        }
    }
}
