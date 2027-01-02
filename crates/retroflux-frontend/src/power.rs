//! Optional, read-only system battery indicator. Never poll a device on the UI thread.
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Default)]
pub(super) struct Monitor {
    pub battery: Option<Battery>,
    // Supervisor warnings are independent of the periodic header sample.
    pub warning: Option<(String, Instant)>,
    pub reader: Option<Arc<dyn Fn() -> Option<Battery> + Send + Sync>>,
    pending: Option<(Receiver<Option<Battery>>, Instant)>,
    due: Option<Instant>,
}

impl Monitor {
    pub fn update(&mut self, now: Instant) -> bool {
        if let Some((rx, wake)) = &mut self.pending {
            let value = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => {
                    if now >= *wake {
                        *wake = now + Duration::from_millis(100);
                    }
                    return false;
                }
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
            self.pending = None;
            return std::mem::replace(&mut self.battery, value) != value;
        }
        if let Some(read) = &self.reader
            && self.due.is_none_or(|t| now >= t)
        {
            self.due = Some(now + Duration::from_secs(60));
            let read = Arc::clone(read);
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("retroflux-power".into())
                .spawn(move || {
                    let _ = tx.send(read());
                })
                .is_ok()
            {
                self.pending = Some((rx, now + Duration::from_millis(100)));
            }
        }
        false
    }

    pub fn deadline(&self) -> Option<Instant> {
        // Hosts compare this against the current time again after waking.
        self.pending.as_ref().map(|(_, wake)| *wake).or(self.due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_polls_share_reader_state_off_the_ui_thread() {
        let caller = std::thread::current().id();
        let sample = Battery {
            percent: 73,
            charging: true,
        };
        let next = std::sync::Mutex::new(Some(sample));
        let mut monitor = Monitor {
            reader: Some(Arc::new(move || {
                assert_ne!(std::thread::current().id(), caller);
                next.lock().unwrap().take()
            })),
            ..Monitor::default()
        };
        let mut now = Instant::now();
        for expected in [Some(sample), None] {
            assert!(!monitor.update(now));
            let end = Instant::now() + Duration::from_secs(2);
            while !monitor.update(now) {
                assert!(Instant::now() < end);
                std::thread::yield_now();
            }
            assert_eq!(monitor.battery, expected);
            now = monitor.deadline().unwrap();
        }
    }

    #[test]
    fn pending_power_reads_only_redraw_on_changes_and_clear_stale_values_on_disconnect() {
        let mut monitor = Monitor {
            battery: Some(Battery {
                percent: 10,
                charging: false,
            }),
            due: Some(Instant::now() + Duration::from_secs(60)),
            ..Monitor::default()
        };
        let due = monitor.deadline().unwrap();
        let now = Instant::now();
        let (tx, rx) = mpsc::channel();
        monitor.pending = Some((rx, now));
        assert!(!monitor.update(now));
        let wake = monitor.deadline().unwrap();
        assert!(wake < due);
        assert_eq!(
            monitor.deadline(),
            Some(wake),
            "querying a wake must not postpone it"
        );
        tx.send(monitor.battery).unwrap();
        assert!(!monitor.update(now));
        assert_eq!(monitor.deadline(), Some(due));

        let (tx, rx) = mpsc::channel();
        monitor.pending = Some((rx, now));
        drop(tx);
        assert!(monitor.update(now));
        assert_eq!(monitor.battery, None);
        assert_eq!(monitor.deadline(), Some(due));
    }
}
