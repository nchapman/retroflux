//! Optional, read-only system battery indicator. Never poll a device on the UI thread.
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use retroflux_ui::{Color, Element, row, text};

use super::menu::{INK, PAPER};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Battery {
    percent: u8,
    charging: bool,
}

impl Battery {
    pub fn badge<'a, M>(self) -> Element<'a, M> {
        let fill = if self.charging {
            text("+", 17.0).center_text().width(22.0).color(PAPER)
        } else {
            let color = if self.percent <= 10 {
                Color::rgb(241, 117, 104)
            } else {
                PAPER
            };
            row([])
                .width(22.0 * f32::from(self.percent) / 100.0)
                .height(10.0)
                .background(color)
        };
        let level = row([fill])
            .width(26.0)
            .height(14.0)
            .padding_x(2.0)
            .background(INK);
        let body = row([level]).padding(2.0).background(PAPER).radius(3.0);
        let tip = row([]).width(2.0).height(8.0).background(PAPER);
        row([body, tip])
            .padding_x(10.0)
            .height(48.0)
            .background(INK)
            .pill()
    }
}

fn read(root: &Path) -> Option<Battery> {
    let devices = std::fs::read_dir(root).ok()?;
    devices.flatten().find_map(|device| {
        let field = |name: &str| std::fs::read_to_string(device.path().join(name)).ok();
        if field("type")?.trim() != "Battery"
            || field("scope").is_some_and(|s| s.trim() == "Device")
            || field("present").is_some_and(|s| s.trim() == "0")
        {
            return None;
        }
        let percent = field("capacity")?.trim().parse().ok()?;
        (percent <= 100).then(|| Battery {
            percent,
            charging: field("status").is_some_and(|s| s.trim() == "Charging"),
        })
    })
}

#[derive(Default)]
pub(super) struct Monitor {
    pub battery: Option<Battery>,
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
        if cfg!(target_os = "linux") && self.due.is_none_or(|t| now >= t) {
            self.due = Some(now + Duration::from_secs(60));
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("retroflux-power".into())
                .spawn(move || {
                    let _ = tx.send(read(Path::new("/sys/class/power_supply")));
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

#[test]
fn battery_ignores_peripherals_and_invalid_levels() {
    let dir = tempfile::tempdir().unwrap();
    let device = dir.path().join("BAT0");
    std::fs::create_dir(&device).unwrap();
    let set = |name: &str, value: &str| std::fs::write(device.join(name), value).unwrap();
    set("type", "Battery\n");
    set("scope", "Device");
    set("capacity", "73\n");
    set("status", "Charging\n");
    assert_eq!(read(dir.path()), None);
    set("scope", "System");
    assert_eq!(
        read(dir.path()),
        Some(Battery {
            percent: 73,
            charging: true
        })
    );
    set("capacity", "101");
    assert_eq!(read(dir.path()), None);
}
