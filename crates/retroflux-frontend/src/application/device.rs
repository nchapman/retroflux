//! Device keys are frontend input, never libretro pad buttons. RetroArch
//! 69a4f0e (runloop.c:6373–6403) excludes opposing directions and accelerates
//! holds. Here one completed press requests at most one confirmed hardware step.
use super::{Application, Backend, Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceKey {
    Menu,
    VolumeDown,
    VolumeUp,
}

#[derive(Debug, Eq, PartialEq)]
pub enum DeviceResponse {
    None,
    Redraw,
    /// Dispatch the same action as a dedicated Menu button.
    Menu,
}

#[derive(Default)]
pub(super) struct Keys {
    menu: bool,
    volume: [bool; 2],
    chord: bool,
    conflict: bool,
}

impl<B: Backend> Application<B> {
    /// Send both edges. Wait for release so either press order can form a
    /// brightness chord without also adjusting volume or opening the menu.
    pub fn device_key(&mut self, key: DeviceKey, down: bool) -> DeviceResponse {
        if self.inactive {
            return DeviceResponse::None;
        }
        let keys = &mut self.keys;
        let up = key == DeviceKey::VolumeUp;
        let held = match key {
            DeviceKey::Menu => &mut keys.menu,
            _ => &mut keys.volume[usize::from(up)],
        };
        if *held == down {
            return DeviceResponse::None;
        }
        *held = down;
        let volume_held = keys.volume.contains(&true);
        if down {
            keys.chord |= keys.menu && volume_held;
            keys.conflict |= keys.volume == [true; 2];
            return DeviceResponse::None;
        }
        let brightness = keys.chord;
        let conflict = keys.conflict;
        if !volume_held {
            keys.conflict = false;
            if !keys.menu {
                keys.chord = false;
            }
        }
        if key == DeviceKey::Menu {
            return if brightness {
                DeviceResponse::None
            } else {
                DeviceResponse::Menu
            };
        }
        if conflict
            || self.setup_visible()
            || (self.playing() && (brightness || !self.menu.live_volume))
        {
            return DeviceResponse::None;
        }
        let target = if brightness {
            Message::Brightness
        } else {
            Message::SpeakerVolume
        };
        if self.menu.adjust_device(target, up) {
            self.repaint = true;
            DeviceResponse::Redraw
        } else {
            DeviceResponse::None
        }
    }
}
