use retroflux_core::AvInfo;

use crate::{VideoGeometry, sys};

pub(crate) fn system_av_info(policy: VideoGeometry, av: AvInfo) -> sys::retro_system_av_info {
    let g = policy.nominal(av).geometry;
    let (max_width, max_height) = policy.max_size().unwrap_or((g.width, g.height));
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
            let g = system_av_info(policy, av).geometry;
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
