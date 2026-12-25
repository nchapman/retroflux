//! Direct scanout via VK_KHR_display, including BaseOS's fixed fbdev mode.
#![allow(unsafe_code)]

use ash::vk;
use retroflux_frontend::AppResult;

const IDENTITY: vk::SurfaceTransformFlagsKHR = vk::SurfaceTransformFlagsKHR::IDENTITY;
const OPAQUE: vk::DisplayPlaneAlphaFlagsKHR = vk::DisplayPlaneAlphaFlagsKHR::OPAQUE;

/// # Safety
/// `gpu` must belong to the live `instance` loaded through `entry` with
/// VK_KHR_display enabled. Destroy the returned surface before the instance.
pub(crate) unsafe fn create(
    entry: &ash::Entry,
    instance: &ash::Instance,
    gpu: vk::PhysicalDevice,
    size: (u32, u32),
) -> AppResult<(vk::SurfaceKHR, Option<u32>)> {
    let khr = ash::khr::display::Instance::new(entry, instance);
    let (width, height) = size;
    let extent = vk::Extent2D { width, height };
    // SAFETY: The caller guarantees the instance and GPU. All indices and
    // handles come from this GPU, and we check each plane/mode pair below.
    unsafe {
        let displays = khr.get_physical_device_display_properties(gpu)?;
        let planes = khr.get_physical_device_display_plane_properties(gpu)?;
        for (index, plane) in planes.iter().enumerate() {
            let index = index as u32;
            let supported = khr.get_display_plane_supported_displays(gpu, index)?;
            for display in &displays {
                if !display.supported_transforms.contains(IDENTITY)
                    || !supported.contains(&display.display)
                    || (plane.current_display != vk::DisplayKHR::null()
                        && plane.current_display != display.display)
                {
                    continue;
                }
                for mode in khr.get_display_mode_properties(gpu, display.display)? {
                    if mode.parameters.visible_region != extent {
                        continue;
                    }
                    let caps = khr.get_display_plane_capabilities(gpu, mode.display_mode, index)?;
                    if !fits(&caps, extent) {
                        continue;
                    }
                    let info = vk::DisplaySurfaceCreateInfoKHR::default()
                        .display_mode(mode.display_mode)
                        .plane_index(index)
                        .plane_stack_index(plane.current_stack_index)
                        .transform(IDENTITY)
                        .global_alpha(1.0)
                        .alpha_mode(OPAQUE)
                        .image_extent(extent);
                    let surface = khr.create_display_plane_surface(&info, None)?;
                    let rate = mode.parameters.refresh_rate;
                    return Ok((surface, (rate != 0).then_some(rate)));
                }
            }
        }
    }
    Err(format!("no upright opaque Vulkan display plane for {width}x{height}").into())
}

fn fits(caps: &vk::DisplayPlaneCapabilitiesKHR, extent: vk::Extent2D) -> bool {
    let at_origin =
        |min: vk::Offset2D, max: vk::Offset2D| min.x <= 0 && min.y <= 0 && max.x >= 0 && max.y >= 0;
    let full_size = |min: vk::Extent2D, max: vk::Extent2D| {
        (min.width..=max.width).contains(&extent.width)
            && (min.height..=max.height).contains(&extent.height)
    };
    caps.supported_alpha.contains(OPAQUE)
        && at_origin(caps.min_src_position, caps.max_src_position)
        && at_origin(caps.min_dst_position, caps.max_dst_position)
        && full_size(caps.min_src_extent, caps.max_src_extent)
        && full_size(caps.min_dst_extent, caps.max_dst_extent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: vk::Extent2D = vk::Extent2D {
        width: 640,
        height: 480,
    };

    fn fixed_plane() -> vk::DisplayPlaneCapabilitiesKHR {
        vk::DisplayPlaneCapabilitiesKHR::default()
            .supported_alpha(OPAQUE)
            .min_src_extent(PANEL)
            .max_src_extent(PANEL)
            .min_dst_extent(PANEL)
            .max_dst_extent(PANEL)
    }

    #[test]
    fn fixed_fbdev_bounds_are_inclusive_and_require_opaque_alpha() {
        let mut caps = fixed_plane();
        assert!(fits(&caps, PANEL));
        caps.supported_alpha = vk::DisplayPlaneAlphaFlagsKHR::GLOBAL;
        assert!(!fits(&caps, PANEL));
    }

    #[test]
    fn both_rectangles_must_fit_unscaled_at_the_origin() {
        let mut caps = fixed_plane();
        caps.min_src_extent.width += 1;
        assert!(!fits(&caps, PANEL));
        caps = fixed_plane();
        caps.max_dst_extent.height -= 1;
        assert!(!fits(&caps, PANEL));
        caps = fixed_plane();
        caps.max_src_position.y = -1;
        assert!(!fits(&caps, PANEL));
        caps = fixed_plane();
        caps.min_dst_position.x = 1;
        assert!(!fits(&caps, PANEL));
    }
}
