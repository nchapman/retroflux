//! Frame-boundary motor state, before any device mapping or gain. A motor
//! retains its last setting until another callback changes it (zero stops).
use retroflux_core::{AvInfo, AvSink, RumbleMotor};

use super::Difference;

// Four recording ports, each weak then strong, little-endian u16.
pub(super) type Levels = [u8; 16];

#[derive(Clone, Default)]
pub(super) struct Feedback {
    pub mode: Option<AvInfo>,
    pub levels: Levels,
}

impl AvSink for Feedback {
    fn configure(&mut self, info: AvInfo) -> bool {
        self.mode = Some(info);
        true
    }

    fn supports_rumble(&self) -> bool {
        true
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        let Some(pair) = self.levels.as_chunks_mut::<4>().0.get_mut(port as usize) else {
            return false;
        };
        let slot = match motor {
            RumbleMotor::Weak => &mut pair[..2],
            RumbleMotor::Strong => &mut pair[2..],
        };
        slot.copy_from_slice(&strength.to_le_bytes());
        true
    }
}

#[derive(serde::Serialize)]
pub(super) struct Change {
    port: usize,
    motor: &'static str,
    reference: u16,
    candidate: u16,
}

pub(super) fn difference(a: &[u8], b: &[u8]) -> Difference {
    let (index, (&left, &right)) = a
        .as_chunks::<2>()
        .0
        .iter()
        .zip(b.as_chunks::<2>().0)
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .expect("different motor levels");
    let port = index / 2;
    let motor = ["weak", "strong"][index % 2];
    let reference = u16::from_le_bytes(left);
    let candidate = u16::from_le_bytes(right);
    Difference {
        channel: "rumble",
        byte: None,
        rumble: Some(Change {
            port,
            motor,
            reference,
            candidate,
        }),
        detail: format!(
            "port {port} (P{}) {motor}: {reference} vs {candidate}",
            port + 1
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_levels_are_independent_persistent_and_checkpointed() {
        let mut sink = Feedback::default();
        assert!(sink.set_rumble(3, RumbleMotor::Weak, 1234));
        assert!(sink.set_rumble(1, RumbleMotor::Strong, u16::MAX));
        let saved = sink.clone();
        assert!(sink.set_rumble(1, RumbleMotor::Strong, 0));
        assert!(sink.set_rumble(1, RumbleMotor::Strong, u16::MAX));
        assert!(sink.set_rumble(3, RumbleMotor::Weak, 1234));
        assert!(!sink.set_rumble(u32::MAX, RumbleMotor::Strong, 1));
        assert_eq!(sink.levels, saved.levels);
        assert!(sink.set_rumble(1, RumbleMotor::Strong, 0));
        assert!(sink.set_rumble(3, RumbleMotor::Weak, 0));
        assert_eq!(sink.levels, Levels::default());
        assert_eq!(
            serde_json::json!(difference(&saved.levels, &sink.levels)),
            serde_json::json!({"channel":"rumble", "port":1, "motor":"strong", "reference":65535, "candidate":0})
        );
    }
}
