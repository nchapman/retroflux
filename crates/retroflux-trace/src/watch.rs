//! Bounded evidence for one physical byte during native diagnostic playback.
//! The producer resolves the mapping *at the store*, never after a bank switch.

use retroflux_core::Location;
use serde::Serialize;
use serde_json::{Value, json};

/// A confirmed store, not an attempted bus write. `pc` is absent unless the
/// producer can identify the executing instruction (not just the last fetch).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Store {
    pub frame: u64,
    /// One-based order among stores to this target across the observed steps.
    pub index: u64,
    pub address: u64,
    pub pc: Option<u64>,
    pub before: u8,
    pub after: u8,
}

/// Scope a watch to a single uninterrupted replay from power-on. Do not carry
/// evidence across loads or unobserved steps. An empty watch proves nothing
/// about writes outside the adapter's declared coverage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Watch {
    target: Location,
    frames: u64,
    last_store: Option<Store>,
    last_change: Option<Store>,
}

impl Watch {
    pub fn new(target: Location) -> Self {
        Self {
            target,
            frames: 0,
            last_store: None,
            last_change: None,
        }
    }

    pub fn target(&self) -> Location {
        self.target
    }

    /// Called by the adapter once before executing each observed SDK step.
    pub fn begin_frame(&mut self) {
        self.frames += 1;
    }

    /// Record the actual bytes on either side of a committed store. Resolve
    /// mirrors in the port; preserve the original logical address here.
    pub fn store(
        &mut self,
        location: Location,
        address: u64,
        pc: Option<u64>,
        before: u8,
        after: u8,
    ) {
        if location != self.target {
            return;
        }
        assert_ne!(self.frames, 0, "call begin_frame before reporting stores");
        let store = Store {
            frame: self.frames,
            index: self.last_store.map_or(1, |s| s.index + 1),
            address,
            pc,
            before,
            after,
        };
        self.last_store = Some(store);
        if before != after {
            self.last_change = Some(store);
        }
    }

    pub fn last_store(&self) -> Option<Store> {
        self.last_store
    }

    pub fn last_change(&self) -> Option<Store> {
        self.last_change
    }

    /// This is single-machine evidence. Pair it with the input identity and
    /// observed address scope in the caller's report, never a private path.
    pub fn report(&self) -> Value {
        json!({
            "schema": "retroflux.watch.v1", "frames": self.frames,
            "region": self.target.region, "offset": self.target.offset,
            "last_store": self.last_store, "last_change": self.last_change,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_share_history_but_remapped_writes_do_not() {
        let target = Location {
            region: "ram",
            offset: 5,
        };
        let mut watch = Watch::new(target);
        watch.begin_frame();
        watch.store(target, 5, Some(32), 0, 3);
        watch.store(
            Location {
                region: "rom",
                ..target
            },
            5,
            None,
            3,
            4,
        );
        watch.store(
            Location {
                offset: 21,
                ..target
            },
            5,
            None,
            4,
            5,
        );
        watch.begin_frame();
        watch.store(target, 37, None, 3, 3);
        let change = watch.last_change().unwrap();
        assert_eq!((change.pc, change.frame, change.address), (Some(32), 1, 5));
        assert_eq!(watch.last_store().unwrap().index, 2);
        let report = watch.report();
        assert_eq!(report["last_store"]["address"], 37);
        assert!(report["last_store"]["pc"].is_null());
        assert_eq!(report["last_change"]["after"], 3);
    }

    #[test]
    fn no_observed_change_is_not_a_claim_about_the_writer() {
        let target = Location {
            region: "ram",
            offset: 0,
        };
        let mut watch = Watch::new(target);
        assert_eq!(watch.target(), target);
        assert!(watch.report()["last_store"].is_null());
        watch.begin_frame();
        watch.store(target, 0, None, 0, 0);
        assert!(watch.report()["last_change"].is_null());
        watch.store(target, 0, None, 0, 1);
        assert_eq!(watch.last_change().unwrap().pc, None);
    }
}
