//! Linux system battery reader shared by the desktop and handheld launchers.
use std::path::Path;

use retroflux_frontend::menu::Battery;

pub fn battery() -> Option<Battery> {
    read(Path::new("/sys/class/power_supply"))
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
    set("capacity", "100");
    set("present", "0\n");
    assert_eq!(read(dir.path()), None);
    set("present", "1");
    set("type", "Mains");
    assert_eq!(read(dir.path()), None);
    set("type", "Battery");
    std::fs::remove_file(device.join("status")).unwrap();
    assert_eq!(
        read(dir.path()),
        Some(Battery {
            percent: 100,
            charging: false
        })
    );
}
