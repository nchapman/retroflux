//! Streaming comparison of two single-CPU bus traces in capture order.

use std::collections::VecDeque;
use std::io;

use retroflux_core::Location;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub ticks: u64,
    pub frame: Option<u32>,
    pub address: u64,
    pub value: u8,
    pub kind: Kind,
    /// Mapping at the time of this access. Used for evidence, not comparison.
    pub location: Option<Location>,
}

impl Event {
    fn same_access(self, other: Self) -> bool {
        self.ticks == other.ticks
            && self.frame == other.frame
            && self.address == other.address
            && self.value == other.value
            && self.kind == other.kind
    }
}

/// Selects writes independently in each stream, without filtering comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    /// Any mapping at this bus address.
    Address(u64),
    /// Any bus address mapped to this location at the time of the write.
    Physical(Location),
}

impl Target {
    /// Match an access independently of its operation kind.
    pub fn matches(self, event: Event) -> bool {
        match self {
            Self::Address(address) => event.address == address,
            Self::Physical(location) => event.location == Some(location),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// One-based position in the input, even when several events share a tick.
    pub index: u64,
    pub event: Event,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Evidence {
    /// Oldest first, ending with the differing event if there was one.
    pub history: Vec<Observation>,
    /// Most recent observed write to the requested target, even outside history.
    pub last_write: Option<Observation>,
    /// Most recent fetch before that write, not proof of the instruction responsible.
    pub fetch_before_write: Option<Observation>,
    /// Most recent observed fetch, not an inferred program counter.
    pub last_fetch: Option<Observation>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Report {
    /// Total events in each stream, including the tail after a difference.
    pub count: u64,
    /// One-based index of the first raw access that differed.
    pub first_difference: Option<u64>,
    pub reference: Evidence,
    pub candidate: Evidence,
}

struct Window {
    history: VecDeque<Observation>,
    last_write: Option<Observation>,
    fetch_before_write: Option<Observation>,
    last_fetch: Option<Observation>,
}

impl Window {
    fn new(history: usize) -> Self {
        Self {
            history: VecDeque::with_capacity(history + 1),
            last_write: None,
            fetch_before_write: None,
            last_fetch: None,
        }
    }

    fn observe(&mut self, index: u64, event: Event, target: Option<Target>, limit: usize) {
        let observation = Observation { index, event };
        self.history.push_back(observation);
        if self.history.len() > limit {
            self.history.pop_front();
        }
        if event.kind == Kind::Fetch {
            self.last_fetch = Some(observation);
        }
        if event.kind == Kind::Write && target.is_some_and(|t| t.matches(event)) {
            self.last_write = Some(observation);
            self.fetch_before_write = self.last_fetch;
        }
    }

    fn finish(self) -> Evidence {
        Evidence {
            history: self.history.into(),
            last_write: self.last_write,
            fetch_before_write: self.fetch_before_write,
            last_fetch: self.last_fetch,
        }
    }
}

/// Compare all raw fields except `location`. Equal ticks preserve input order.
/// Evidence stops at and includes the first difference, with up to `history`
/// preceding events. On a match it covers the end of the stream and retains
/// only the last `history` events. Neither limit restricts write or fetch lookup.
///
/// Rejects history above 64, empty or unequal-length streams, decreasing ticks
/// and input errors, including failures after a difference.
pub fn compare(
    mut reference: impl Iterator<Item = io::Result<Event>>,
    mut candidate: impl Iterator<Item = io::Result<Event>>,
    target: Option<Target>,
    history: usize,
) -> io::Result<Report> {
    if history > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "history must not exceed 64",
        ));
    }
    let mut left = Window::new(history);
    let mut right = Window::new(history);
    let mut count = 0;
    let mut first_difference = None;
    let mut previous = (0, 0);
    loop {
        let (a, b) = match (reference.next().transpose()?, candidate.next().transpose()?) {
            (Some(a), Some(b)) => (a, b),
            (None, None) => break,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unequal event counts",
                ));
            }
        };
        count += 1;
        if a.ticks < previous.0 || b.ticks < previous.1 {
            let side = if a.ticks < previous.0 {
                "reference"
            } else {
                "candidate"
            };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{side} ticks decreased at event {count}"),
            ));
        }
        previous = (a.ticks, b.ticks);
        if first_difference.is_none() {
            let differs = !a.same_access(b);
            let limit = history + usize::from(differs);
            left.observe(count, a, target, limit);
            right.observe(count, b, target, limit);
            if differs {
                first_difference = Some(count);
            }
        }
    }
    if count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty event streams",
        ));
    }
    Ok(Report {
        count,
        first_difference,
        reference: left.finish(),
        candidate: right.finish(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: Event = Event {
        ticks: 1,
        frame: None,
        address: 10,
        value: 7,
        kind: Kind::Read,
        location: None,
    };
    const FETCH: Event = Event {
        kind: Kind::Fetch,
        ..READ
    };
    const WRITE: Event = Event {
        kind: Kind::Write,
        ..READ
    };

    fn stream(events: &[Event]) -> impl Iterator<Item = io::Result<Event>> {
        events.iter().copied().map(Ok)
    }

    #[test]
    fn every_raw_field_matters_even_with_zero_history() {
        for changed in [
            Event { ticks: 2, ..READ },
            Event {
                frame: Some(0),
                ..READ
            },
            Event {
                address: 11,
                ..READ
            },
            Event { value: 8, ..READ },
            FETCH,
        ] {
            let report = compare(stream(&[READ]), stream(&[changed]), None, 0).unwrap();
            assert_eq!(report.first_difference, Some(1));
            assert_eq!(
                report.reference.history,
                [Observation {
                    index: 1,
                    event: READ
                }]
            );
            assert_eq!(
                report.candidate.history,
                [Observation {
                    index: 1,
                    event: changed
                }]
            );
        }
    }

    #[test]
    fn mappings_select_writes_without_changing_comparison() {
        let bank = Location {
            region: "bank-a",
            offset: 5,
        };
        let other = Location {
            region: "bank-b",
            offset: 5,
        };
        let mapped = Event {
            location: Some(bank),
            ..WRITE
        };
        let alias = Event {
            address: 20,
            ..mapped
        };
        let remapped = Event {
            location: Some(other),
            ..WRITE
        };
        let left = [mapped, alias, remapped, WRITE];
        let right = [
            mapped,
            Event {
                location: None,
                ..alias
            },
            remapped,
            WRITE,
        ];
        let report = compare(
            stream(&left),
            stream(&right),
            Some(Target::Physical(bank)),
            0,
        )
        .unwrap();
        assert_eq!(report.first_difference, None);
        assert!(report.reference.history.is_empty());
        assert_eq!(
            report.reference.last_write,
            Some(Observation {
                index: 2,
                event: alias
            })
        );
        assert_eq!(
            report.candidate.last_write,
            Some(Observation {
                index: 1,
                event: mapped
            })
        );

        let report = compare(stream(&left), stream(&right), Some(Target::Address(10)), 1).unwrap();
        assert_eq!(
            report.reference.last_write,
            Some(Observation {
                index: 4,
                event: WRITE
            })
        );
        assert_eq!(
            report.reference.history,
            [Observation {
                index: 4,
                event: WRITE
            }]
        );
    }

    #[test]
    fn equal_ticks_use_input_order_and_evidence_freezes_at_first_difference() {
        let left = [FETCH, WRITE, READ, WRITE, FETCH, WRITE];
        let right = [FETCH, WRITE, READ, FETCH, WRITE, FETCH];
        let report = compare(stream(&left), stream(&right), Some(Target::Address(10)), 1).unwrap();
        assert_eq!(report.count, 6);
        assert_eq!(report.first_difference, Some(4));
        assert_eq!(
            report.reference.history,
            [
                Observation {
                    index: 3,
                    event: READ
                },
                Observation {
                    index: 4,
                    event: WRITE
                }
            ]
        );
        assert_eq!(report.reference.last_write.unwrap().index, 4);
        assert_eq!(report.reference.last_fetch.unwrap().index, 1);
        assert_eq!(report.candidate.last_write.unwrap().index, 2);
        assert_eq!(report.candidate.last_fetch.unwrap().index, 4);
    }

    #[test]
    fn rolling_history_is_bounded_and_ordered() {
        let events = || (1..=1000).map(|ticks| Ok(Event { ticks, ..WRITE }));
        let report = compare(events(), events(), None, 64).unwrap();
        assert_eq!(report.reference, report.candidate);
        assert_eq!(report.reference.last_write, None);
        assert_eq!(report.reference.history.len(), 64);
        for (index, observation) in (937..=1000).zip(report.reference.history) {
            assert_eq!(observation.index, index);
            assert_eq!(observation.event.ticks, index);
        }
        assert_eq!(
            compare(events(), events(), None, 65).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn reject_empty_or_unequal_streams_and_regressions_after_difference() {
        let regressed = Event { ticks: 0, ..READ };
        for (a, b) in [
            (&[][..], &[][..]),
            (&[READ], &[FETCH, READ]),
            (&[READ, regressed], &[FETCH, READ]),
        ] {
            for (left, right) in [(a, b), (b, a)] {
                let err = compare(stream(left), stream(right), None, 0).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            }
        }
    }

    #[test]
    fn propagate_input_errors_after_difference_on_either_side() {
        let broken = || [Ok(FETCH), Err(io::ErrorKind::UnexpectedEof.into())].into_iter();
        for result in [
            compare(stream(&[READ, READ]), broken(), None, 0),
            compare(broken(), stream(&[READ, READ]), None, 0),
        ] {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
    }
}
