//! Translate launcher and model facts once, before opening any resources.
use retroflux_frontend::{AppResult, Platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    DirectRgb565 {
        size: (u32, u32),
        require_drain: bool,
    },
    RotatedXrgb8888,
    MiGfx,
}

impl Display {
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::DirectRgb565 { size, .. } => size,
            // Only the 640-wide Plus has a validated framebuffer trial.
            Self::RotatedXrgb8888 | Self::MiGfx => (640, 480),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    pub display: Display,
    pub volume_keys: bool,
    pub audio_latency_ms: u32,
}

impl Device {
    pub fn local(high_resolution: bool) -> Self {
        Self {
            display: Display::DirectRgb565 {
                size: if high_resolution {
                    (752, 560)
                } else {
                    (640, 480)
                },
                require_drain: false,
            },
            volume_keys: false,
            audio_latency_ms: 32,
        }
    }

    pub fn lessui(model: &str) -> AppResult<Self> {
        let (high_resolution, volume_keys) = match model {
            "miyoomini" => (false, false),
            "miyoomini560p" => (true, false),
            "miyoominiplus" => (false, true),
            "miyoominiplus560p" => (true, true),
            _ => return Err("Expected a Miyoo Mini or Mini Plus running LessUI".into()),
        };
        let local = Self::local(high_resolution);
        Ok(Self {
            display: Display::DirectRgb565 {
                size: local.size(),
                require_drain: true,
            },
            volume_keys,
            ..local
        })
    }

    /// Only the authorized Plus launcher can request direct framebuffer access.
    /// Smoke fixtures always request SDL, independent of the environment.
    pub fn onion(request: Option<&str>) -> AppResult<Self> {
        let display = match request {
            None | Some("sdl") => Display::RotatedXrgb8888,
            Some("gfx") => Display::MiGfx,
            _ => return Err("Expected RETROFLUX_MIYOO_VIDEO=gfx or sdl".into()),
        };
        Ok(Self {
            display,
            volume_keys: true,
            // 32 ms repeatedly starved the callback and 48 ms still had
            // occasional underruns in cold starts on the Plus under Onion.
            audio_latency_ms: 64,
        })
    }

    pub fn size(self) -> (u32, u32) {
        self.display.size()
    }
}

impl retroflux_handheld::Profile for Device {
    fn data_directory(self) -> &'static str {
        ".userdata/miyoomini/Retroflux"
    }

    fn platform(self) -> Platform {
        Platform::MiyooMini
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_and_button_layout_are_independent() {
        for (name, size, volume_keys) in [
            ("miyoomini", (640, 480), false),
            ("miyoominiplus", (640, 480), true),
            ("miyoomini560p", (752, 560), false),
            ("miyoominiplus560p", (752, 560), true),
        ] {
            let device = Device::lessui(name).unwrap();
            assert_eq!((device.size(), device.volume_keys), (size, volume_keys));
            assert_eq!(device.audio_latency_ms, 32);
            assert_eq!(
                device.display,
                Display::DirectRgb565 {
                    size,
                    require_drain: true
                }
            );
            assert_eq!(
                Device::local(size.1 == 560).display,
                Display::DirectRgb565 {
                    size,
                    require_drain: false
                }
            );
        }
        assert!(Device::lessui("brick").is_err());
        assert!(Device::lessui("miyoominiflip").is_err());
    }

    #[test]
    fn accelerated_trial_changes_only_the_display_backend() {
        let defaults = Device::onion(None).unwrap();
        assert_eq!(defaults, Device::onion(Some("sdl")).unwrap());
        assert_eq!(defaults.display, Display::RotatedXrgb8888);
        assert_eq!(defaults.audio_latency_ms, 64);
        assert!(defaults.volume_keys);
        assert_eq!(
            Device::onion(Some("gfx")).unwrap(),
            Device {
                display: Display::MiGfx,
                ..defaults
            }
        );
        assert!(Device::onion(Some("auto")).is_err());
    }
}
