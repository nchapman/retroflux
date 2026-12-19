//! Context-free worker callbacks can only publish scalar motor state. The
//! loader leases the process to one core, whose workers must stop by deinit.
//! Clear the slots on first negotiation, before handing out the callback; an
//! unnegotiated session never reads them. No host or route is shared.

use std::sync::atomic::{AtomicU32, Ordering};

use retroflux_core::{AvSink, RumbleMotor};

const PORTS: usize = 16;
const MOTORS: [RumbleMotor; 2] = [RumbleMotor::Strong, RumbleMotor::Weak];
// Every u16 value is meaningful, including zero (stop).
const EMPTY: u32 = u32::MAX;
static PENDING: [[AtomicU32; 2]; PORTS] = [const { [const { AtomicU32::new(EMPTY) }; 2] }; PORTS];

fn slot(port: u32, motor: RumbleMotor) -> Option<&'static AtomicU32> {
    let pair = PENDING.get(port as usize)?;
    Some(match motor {
        RumbleMotor::Strong => &pair[0],
        RumbleMotor::Weak => &pair[1],
    })
}

pub(super) fn publish(port: u32, motor: RumbleMotor, strength: u16) {
    if let Some(slot) = slot(port, motor) {
        // Each slot is the entire message; there is no other data to publish.
        slot.store(u32::from(strength), Ordering::Relaxed);
    }
}

pub(super) struct Mailbox {
    ports: usize,
}

impl Mailbox {
    pub(super) fn new(max_users: Option<u32>) -> Self {
        for slot in PENDING.iter().flatten() {
            slot.store(EMPTY, Ordering::Relaxed);
        }
        Self {
            ports: max_users.map_or(PORTS, |n| PORTS.min(n as usize)),
        }
    }

    pub(super) fn supersede(&self, port: u32, motor: RumbleMotor) {
        if let Some(slot) = slot(port, motor) {
            slot.store(EMPTY, Ordering::Relaxed);
        }
    }

    pub(super) fn drain(&self, sink: &mut dyn AvSink) {
        for (port, pair) in PENDING[..self.ports].iter().enumerate() {
            for (motor, slot) in MOTORS.into_iter().zip(pair) {
                if let Ok(strength) = u16::try_from(slot.swap(EMPTY, Ordering::Relaxed)) {
                    sink.set_rumble(port as u32, motor, strength);
                }
            }
        }
    }
}
