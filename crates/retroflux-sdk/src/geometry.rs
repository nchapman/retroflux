use crate::AvInfo;

/// How the libretro export advertises video. Pass the same declaration to
/// the export macro and the native/export parity checker.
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
    /// The advertised base and maximum both follow the active raster.
    pub const EXACT: Self = Self {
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
    /// size stays, since the picture covers the same display. Reject a zero
    /// factor or overflow rather than producing unusable bounds.
    pub fn scaled(mut self, scale: u32) -> Option<Self> {
        if scale == 0 {
            return None;
        }
        if let Some((width, height)) = &mut self.max_size {
            *width = width.checked_mul(scale)?;
            *height = height.checked_mul(scale)?;
        }
        Some(self)
    }

    /// Whether this mode is valid and its raster fits the available bounds.
    pub fn accepts(self, av: AvInfo) -> bool {
        av.is_valid()
            && self.max_size.is_none_or(|(width, height)| {
                av.geometry.width <= width && av.geometry.height <= height
            })
    }

    /// Return the advertised mode without changing the submitted raster.
    /// Maxima are either fixed for the export or equal to the base dimensions,
    /// so equality of nominal modes covers the entire frontend AV contract.
    pub fn nominal(self, mut av: AvInfo) -> AvInfo {
        av.geometry.width = self.base_width.unwrap_or(av.geometry.width);
        av.geometry.height = self.base_height.unwrap_or(av.geometry.height);
        av
    }

    /// Fixed maximum width and height, or `None` to follow the active raster.
    pub fn max_size(self) -> Option<(u32, u32)> {
        self.max_size
    }
}
