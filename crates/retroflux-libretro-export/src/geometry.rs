use retroflux_core::AvInfo;

use crate::sys;

/// How [`export_core!`](crate::export_core) advertises software video to libretro.
/// By default both base and maximum dimensions track the exact SDK mode.
/// A bounded display can fix either base dimension independently, without
/// changing which pixels the emulator must submit.
#[derive(Clone, Copy, Debug)]
pub struct VideoGeometry {
    max_size: Option<(u32, u32)>,
    base_width: Option<u32>,
    base_height: Option<u32>,
}

impl VideoGeometry {
    pub(crate) const EXACT: Self = Self {
        max_size: None,
        base_width: None,
        base_height: None,
    };

    /// Reserve fixed maximum dimensions. Both base dimensions still follow
    /// the SDK mode. Load or configuration fails if the mode exceeds the bounds.
    /// A core can scale both maxima at load with `Emulator::video_scale`.
    /// Panics if either maximum is zero.
    pub const fn bounded(max_width: u32, max_height: u32) -> Self {
        assert!(max_width > 0 && max_height > 0, "empty video bounds");
        Self {
            max_size: Some((max_width, max_height)),
            ..Self::EXACT
        }
    }

    /// Advertise a fixed nominal width. Panics if zero or above the maximum.
    #[must_use]
    pub const fn with_base_width(mut self, width: u32) -> Self {
        assert!(
            width > 0 && width <= self.max_size.unwrap().0,
            "invalid base width"
        );
        self.base_width = Some(width);
        self
    }

    /// Advertise a fixed nominal height. Panics if zero or above the maximum.
    #[must_use]
    pub const fn with_base_height(mut self, height: u32) -> Self {
        assert!(
            height > 0 && height <= self.max_size.unwrap().1,
            "invalid base height"
        );
        self.base_height = Some(height);
        self
    }

    /// Enlarge declared maxima for a load at higher resolution. The nominal
    /// size stays, since the picture covers the same display.
    pub(crate) fn scaled(mut self, scale: u32) -> Option<Self> {
        if let Some((width, height)) = &mut self.max_size {
            *width = width.checked_mul(scale)?;
            *height = height.checked_mul(scale)?;
        }
        Some(self)
    }

    pub(crate) fn accepts(self, av: AvInfo) -> bool {
        av.is_valid()
            && self.max_size.is_none_or(|(width, height)| {
                av.geometry.width <= width && av.geometry.height <= height
            })
    }

    // Maxima are either fixed for the export or equal to the base dimensions,
    // so equality of nominal modes covers the entire frontend AV contract.
    pub(crate) fn nominal(self, mut av: AvInfo) -> AvInfo {
        av.geometry.width = self.base_width.unwrap_or(av.geometry.width);
        av.geometry.height = self.base_height.unwrap_or(av.geometry.height);
        av
    }

    pub(crate) fn system_av_info(self, av: AvInfo) -> sys::retro_system_av_info {
        let g = self.nominal(av).geometry;
        let (max_width, max_height) = self.max_size.unwrap_or((g.width, g.height));
        sys::retro_system_av_info {
            geometry: sys::retro_game_geometry {
                base_width: g.width,
                base_height: g.height,
                max_width,
                max_height,
                aspect_ratio: g.aspect_ratio.unwrap_or_default(),
            },
            timing: sys::retro_system_timing {
                fps: av.frames_per_second,
                sample_rate: av.sample_rate_hz,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::Geometry;

    #[test]
    fn only_fixed_axes_hide_raster_changes() {
        let av = AvInfo {
            geometry: Geometry {
                width: 320,
                height: 400,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 0.,
        };
        let bounded = VideoGeometry::bounded(640, 480);
        let short = bounded.with_base_height(200);
        for (policy, expected) in [
            (VideoGeometry::EXACT, (320, 400, 320, 400)),
            (bounded, (320, 400, 640, 480)),
            (short, (320, 200, 640, 480)),
            (short.with_base_width(160), (160, 200, 640, 480)),
        ] {
            let g = policy.system_av_info(av).geometry;
            assert_eq!(
                (g.base_width, g.base_height, g.max_width, g.max_height),
                expected
            );
        }
    }

    #[test]
    #[should_panic(expected = "empty video bounds")]
    fn maxima_must_be_positive() {
        VideoGeometry::bounded(512, 0);
    }

    #[test]
    #[should_panic(expected = "invalid base width")]
    fn nominal_width_cannot_exceed_the_framebuffer() {
        let _ = VideoGeometry::bounded(256, 239).with_base_width(512);
    }

    #[test]
    #[should_panic(expected = "invalid base height")]
    fn nominal_height_must_be_positive() {
        let _ = VideoGeometry::bounded(512, 239).with_base_height(0);
    }
}
