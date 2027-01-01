//! The launcher selects hardware. SDL receives a display extent and a raw
//! joystick layout, never a firmware path or a model-specific dispatch table.
use std::ffi::OsStr;
use std::path::Path;

use retroflux_frontend::{AppResult, DeviceKey, Platform};
use retroflux_input::Button;
use serde::Deserialize;

use crate::Storage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Brick,
    Panel(u32, u32),
}

impl Device {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Brick => "Retroflux — TrimUI Brick",
            Self::Panel(..) => "Retroflux",
        }
    }

    pub const fn size(self) -> (u32, u32) {
        match self {
            Self::Brick => (1024, 768),
            Self::Panel(w, h) => (w, h),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Profile {
    Brick,
    Supplied {
        display: Device,
        data: String,
        pad: Layout,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    name: String,
    buttons: Vec<Option<Key>>,
    axes: u8,
    hats: u8,
    pub dpad: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Pad(Button),
    Device(DeviceKey),
}

impl Key {
    fn parse(value: &str) -> AppResult<Self> {
        use Button::*;
        Ok(match value {
            "A" => Self::Pad(A),
            "B" => Self::Pad(B),
            "X" => Self::Pad(X),
            "Y" => Self::Pad(Y),
            "Start" => Self::Pad(Start),
            "Select" => Self::Pad(Select),
            "L" => Self::Pad(L),
            "R" => Self::Pad(R),
            "L2" => Self::Pad(L2),
            "R2" => Self::Pad(R2),
            "L3" => Self::Pad(L3),
            "R3" => Self::Pad(R3),
            "Menu" => Self::Device(DeviceKey::Menu),
            "VolumeDown" => Self::Device(DeviceKey::VolumeDown),
            "VolumeUp" => Self::Device(DeviceKey::VolumeUp),
            _ => return Err(format!("Unknown handheld binding: {value}").into()),
        })
    }
}

impl Layout {
    pub fn binding(&self, index: u8) -> Option<Key> {
        self.buttons.get(usize::from(index)).copied().flatten()
    }

    pub fn matches(&self, name: &str, buttons: u32, axes: u32, hats: u32) -> bool {
        self.name == name
            && self.buttons.len() == buttons as usize
            && u32::from(self.axes) == axes
            && u32::from(self.hats) == hats
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    v: u8,
    device: String,
    size: (u32, u32),
    userdata: String,
    pad: Joystick,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Joystick {
    name: String,
    buttons: Vec<Option<String>>,
    axes: u8,
    hats: u8,
    dpad: u8,
}

impl Profile {
    pub fn parse(model: Option<&OsStr>, json: Option<&OsStr>) -> AppResult<Self> {
        let model = model
            .and_then(OsStr::to_str)
            .filter(|s| !s.is_empty())
            .ok_or("--device requires RETROFLUX_DEVICE")?;
        if model == "brick" && json.is_none() {
            return Ok(Self::Brick);
        }
        let text = json
            .and_then(OsStr::to_str)
            .filter(|s| s.len() <= 4096)
            .ok_or("Missing or invalid RETROFLUX_PROFILE")?;
        let Description {
            v,
            device,
            size: (w, h),
            userdata,
            pad,
        } = serde_json::from_str(text)?;
        if v != 1 || device != model || !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
            return Err("Invalid handheld profile version, device or size".into());
        }
        // The launcher selects one preferences namespace, never a path to saves.
        if userdata.is_empty()
            || userdata.len() > 64
            || !userdata
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err("Invalid handheld userdata namespace".into());
        }
        if pad.name.trim().is_empty()
            || pad.name.contains(char::is_control)
            || pad.dpad >= pad.hats
            || pad.buttons.len() > 256
        {
            return Err("Invalid handheld joystick".into());
        }
        let mut buttons = Vec::new();
        for name in pad.buttons {
            let key = name.as_deref().map(Key::parse).transpose()?;
            if key.is_some() && buttons.contains(&key) {
                return Err("Duplicate handheld binding".into());
            }
            buttons.push(key);
        }
        for required in [
            Key::Pad(Button::A),
            Key::Pad(Button::B),
            Key::Device(DeviceKey::Menu),
        ] {
            if !buttons.contains(&Some(required)) {
                return Err("Handheld requires A, B and Menu".into());
            }
        }
        Ok(Self::Supplied {
            display: Device::Panel(w, h),
            data: format!(".userdata/{userdata}/Retroflux"),
            pad: Layout {
                name: pad.name,
                buttons,
                axes: pad.axes,
                hats: pad.hats,
                dpad: pad.dpad,
            },
        })
    }

    pub fn storage(self, root: Option<&OsStr>) -> AppResult<Storage> {
        let root = Path::new(root.ok_or("Missing RETROFLUX_STORAGE")?);
        if !root.is_absolute() {
            return Err("RETROFLUX_STORAGE must be an absolute card root".into());
        }
        Storage::card(self, root)
    }

    pub fn display(&self) -> Device {
        match self {
            Self::Brick => Device::Brick,
            Self::Supplied { display, .. } => *display,
        }
    }

    pub fn layout(&self) -> Option<&Layout> {
        match self {
            Self::Brick => None,
            Self::Supplied { pad, .. } => Some(pad),
        }
    }
}

impl retroflux_handheld::Profile for Profile {
    fn data_directory(&self) -> &str {
        match self {
            Self::Brick => ".userdata/tg5040/Retroflux",
            Self::Supplied { data, .. } => data,
        }
    }
    fn platform(&self) -> Platform {
        match self {
            Self::Brick => Platform::TrimuiBrick,
            Self::Supplied { .. } => Platform::Handheld,
        }
    }
}

#[cfg(test)]
pub const EXAMPLE: &str = r#"{"v":1,"device":"example","size":[800,600],"userdata":"test-card",
    "pad":{"name":"Example pad","buttons":["Menu","R2","A","B","X","Y",null,"L2","VolumeUp","VolumeDown"],"axes":2,"hats":2,"dpad":1}}"#;

#[cfg(test)]
pub fn example() -> Profile {
    Profile::parse(Some(OsStr::new("example")), Some(OsStr::new(EXAMPLE))).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_mismatched_or_unsafe_profiles() {
        let model = Some(OsStr::new("example"));
        for (old, new) in [
            ("example", "other"),
            ("\"v\":1", "\"v\":2"),
            ("800", "0"),
            ("600", "99999"),
            ("test-card", "../saves"),
            ("test-card", "/tmp"),
            ("test-card", ""),
            ("Menu", "Unknown"),
            ("Menu", "R"),
            ("R2", "A"),
            ("\"dpad\":1", "\"dpad\":2"),
            ("axes", "axis"),
        ] {
            let value = EXAMPLE.replace(old, new);
            assert!(
                Profile::parse(model, Some(OsStr::new(&value))).is_err(),
                "{value}"
            );
        }
        assert!(Profile::parse(Some(OsStr::new("brick")), Some(OsStr::new(EXAMPLE))).is_err());
    }
}
