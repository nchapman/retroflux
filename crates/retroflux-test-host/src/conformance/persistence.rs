//! Persistent storage lives outside normal machine snapshots.

use std::cell::Cell;

use retroflux_core::{Rtc, SaveRam};
use retroflux_sdk::{CoreError, Emulator, NativeSession};

use super::{Channel, Frame, Machine, difference, equal};

pub(super) fn compare<E: Emulator>(
    left: &NativeSession<E>,
    right: &NativeSession<E>,
    required: &[Channel],
) -> Result<(), CoreError> {
    for (channel, a, b) in [
        (Channel::Save, left.battery(), right.battery()),
        (Channel::Rtc, left.rtc(), right.rtc()),
    ] {
        if (a.is_empty() || b.is_empty()) && required.contains(&channel) {
            return Err(format!("{channel:?} unavailable").into());
        }
        if a != b {
            equal(channel, &copy(a), &copy(b))?;
        }
    }
    subsystem_regions(left, right, |id, a, b| {
        if a != b {
            equal_subsystem(id, &copy(a), b)?;
        }
        Ok(())
    })
}

impl<E: Emulator> Machine<E> {
    /// Return whether the destination changed.
    pub(super) fn copy_persistence(
        &mut self,
        source: &NativeSession<E>,
    ) -> Result<bool, CoreError> {
        let mut changed =
            self.session.battery() != source.battery() || self.session.rtc() != source.rtc();
        subsystem_regions(source, &self.session, |_, src, dst| {
            changed |= src != dst;
            for (from, to) in src.iter().zip(dst) {
                to.set(from.get());
            }
            Ok(())
        })?;
        let mut frame = Frame::default();
        let mut host = self.capture.host(&mut frame);
        self.session
            .restore_save_ram(&mut host, &copy(source.battery()))?;
        self.session.restore_rtc(&mut host, &copy(source.rtc()))?;
        Ok(changed)
    }
}

// NativeSession exposes active regions in declaration order. Disabled regions
// are omitted, so matching counts alone cannot establish the same layout.
fn subsystem_regions<E: Emulator>(
    left: &NativeSession<E>,
    right: &NativeSession<E>,
    mut visit: impl FnMut(u32, &[Cell<u8>], &[Cell<u8>]) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    let mut other = right.subsystem_memory();
    for (id, a) in left.subsystem_memory() {
        let Some((other_id, b)) = other.next() else {
            return Err(format!("missing subsystem memory {id}").into());
        };
        if id != other_id || a.len() != b.len() {
            return Err(format!(
                "subsystem memory layout differs: {id} ({} bytes) vs {other_id} ({} bytes)",
                a.len(),
                b.len()
            )
            .into());
        }
        visit(id, a, b)?;
    }
    if let Some((id, _)) = other.next() {
        return Err(format!("unexpected subsystem memory {id}").into());
    }
    Ok(())
}

pub(super) fn equal_subsystem(
    id: u32,
    expected: &[u8],
    actual: &[Cell<u8>],
) -> Result<(), CoreError> {
    if let Some(diff) = difference(Channel::Save, expected, &copy(actual)) {
        return Err(format!("subsystem memory {id}: {}", diff.detail).into());
    }
    Ok(())
}

pub(super) fn copy(bytes: &[Cell<u8>]) -> Vec<u8> {
    bytes.iter().map(Cell::get).collect()
}
