//! Optional, read-only system battery indicator. Never poll a device on the UI thread.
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
    pub reader: Option<fn() -> Option<Battery>>,
    pending: Option<Receiver<Option<Battery>>>,
    due: Option<Instant>,
}

impl Monitor {
    pub fn update(&mut self, now: Instant) -> bool {
        if let Some(rx) = &self.pending {
            let value = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
            self.pending = None;
            return std::mem::replace(&mut self.battery, value) != value;
        }
        if let Some(read) = self.reader
            && self.due.is_none_or(|t| now >= t)
        {
            self.due = Some(now + Duration::from_secs(60));
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("retroflux-power".into())
                .spawn(move || {
                    let _ = tx.send(read());
                })
                .is_ok()
            {
                self.pending = Some(rx);
            }
        }
        false
    }

    pub fn deadline(&self) -> Option<Instant> {
        if self.pending.is_some() {
            Some(Instant::now() + Duration::from_millis(100))
        } else {
            self.due
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        monitor.pending = Some(rx);
        assert!(!monitor.update(now));
        assert!(monitor.deadline().unwrap() < due);
        tx.send(monitor.battery).unwrap();
        assert!(!monitor.update(now));
        assert_eq!(monitor.deadline(), Some(due));

        let (tx, rx) = mpsc::channel();
        monitor.pending = Some(rx);
        drop(tx);
        assert!(monitor.update(now));
        assert_eq!(monitor.battery, None);
        assert_eq!(monitor.deadline(), Some(due));
    }
}
