//! WSI resources are indexed by acquired image, not libretro sync index.
//! In particular the submit fence does NOT retire a queue-present wait.

use ash::{Device, Entry, khr, vk};

use super::super::context::Context;
use super::super::frame::SLOTS;
use super::pipeline::Pipeline;

#[derive(Default)]
pub(super) struct Target {
    view: vk::ImageView,
    pub framebuffer: vk::Framebuffer,
    pub finished: vk::Semaphore,
}

pub(super) struct Swapchain {
    device: Device,
    pub loader: khr::swapchain::Device,
    pub handle: vk::SwapchainKHR,
    pub extent: vk::Extent2D,
    pub size: (u32, u32),
    pub targets: Vec<Target>,
    pub overlay: Pipeline,
    pub format: vk::Format,
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        // SAFETY: Presenter drains both submissions and presentations before
        // replacing or dropping a live chain. Partial construction has no users.
        unsafe {
            for target in &self.targets {
                self.device.destroy_semaphore(target.finished, None);
                self.device.destroy_framebuffer(target.framebuffer, None);
                self.device.destroy_image_view(target.view, None);
            }
            self.loader.destroy_swapchain(self.handle, None);
        }
    }
}

fn choose_format(formats: &[vk::SurfaceFormatKHR]) -> Result<vk::SurfaceFormatKHR, String> {
    // Vulkan's singleton wildcard leaves the format (not color space) to us.
    if let [any] = formats
        && any.format == vk::Format::UNDEFINED
        && any.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
    {
        return Ok(any.format(vk::Format::B8G8R8A8_UNORM));
    }
    formats
        .iter()
        .copied()
        .find(|f| {
            f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                && matches!(
                    f.format,
                    vk::Format::B8G8R8A8_UNORM | vk::Format::R8G8B8A8_UNORM
                )
        })
        .ok_or_else(|| "Vulkan surface lacks a nonlinear UNORM color target".into())
}

const ALPHA: vk::CompositeAlphaFlagsKHR = vk::CompositeAlphaFlagsKHR::OPAQUE;
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::COLOR_ATTACHMENT;

fn supports_target(caps: &vk::SurfaceCapabilitiesKHR) -> bool {
    caps.supported_composite_alpha.contains(ALPHA) && caps.supported_usage_flags.contains(USAGE)
}

// Use the same requirements before accepting SET_HW_RENDER and when creating
// the actual chain. Extent is transient (the window may be suspended).
pub(in crate::loader::vulkan) fn query_target(
    query: &khr::surface::Instance,
    gpu: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
) -> Result<
    (
        vk::SurfaceCapabilitiesKHR,
        vk::SurfaceFormatKHR,
        vk::PresentModeKHR,
    ),
    String,
> {
    // SAFETY: This device and surface belong to the same live instance;
    // a graphics and compute family was checked for presentation support.
    let (caps, formats, modes) = unsafe {
        (
            query
                .get_physical_device_surface_capabilities(gpu, surface)
                .map_err(|e| e.to_string())?,
            query
                .get_physical_device_surface_formats(gpu, surface)
                .map_err(|e| e.to_string())?,
            query
                .get_physical_device_surface_present_modes(gpu, surface)
                .map_err(|e| e.to_string())?,
        )
    };
    let format = choose_format(&formats)?;
    if !supports_target(&caps) {
        return Err("unsupported Vulkan surface alpha or color attachment usage".into());
    }
    let mode = if modes.contains(&vk::PresentModeKHR::MAILBOX) {
        vk::PresentModeKHR::MAILBOX
    } else if modes.contains(&vk::PresentModeKHR::FIFO) {
        vk::PresentModeKHR::FIFO
    } else {
        return Err("no compatible Vulkan presentation mode".into());
    };
    Ok((caps, format, mode))
}

fn drawable_extent(caps: vk::SurfaceCapabilitiesKHR, size: (u32, u32)) -> Option<vk::Extent2D> {
    let min = caps.min_image_extent;
    let max = caps.max_image_extent;
    let extent = if caps.current_extent.width == u32::MAX {
        vk::Extent2D {
            width: size.0.clamp(min.width, max.width),
            height: size.1.clamp(min.height, max.height),
        }
    } else {
        caps.current_extent
    };
    (extent.width != 0 && extent.height != 0).then_some(extent)
}

#[test]
fn minimized_extent_defers_swapchain_until_restored() {
    let size = (640, 480);
    let full = vk::Extent2D {
        width: size.0,
        height: size.1,
    };
    let caps = vk::SurfaceCapabilitiesKHR::default().max_image_extent(full);
    assert_eq!(drawable_extent(caps, size), None);
    assert_eq!(
        drawable_extent(
            caps.current_extent(vk::Extent2D { height: 0, ..full }),
            size
        ),
        None
    );
    assert_eq!(drawable_extent(caps.current_extent(full), size), Some(full));
    let variable = vk::Extent2D {
        width: u32::MAX,
        height: u32::MAX,
    };
    assert_eq!(
        drawable_extent(caps.current_extent(variable), size),
        Some(full)
    );
}

impl Swapchain {
    pub fn try_create(
        entry: &Entry,
        ctx: &Context,
        size: (u32, u32),
    ) -> Result<Option<Self>, String> {
        let surface = ctx.surface();
        let query = khr::surface::Instance::new(entry, ctx.instance());
        let (caps, format, mode) = query_target(&query, ctx.gpu, surface)?;
        // WSI may see minimization before the host's size notification.
        let Some(extent) = drawable_extent(caps, size) else {
            return Ok(None);
        };
        let mut count = caps.min_image_count.max(SLOTS);
        if caps.max_image_count != 0 {
            count = count.min(caps.max_image_count);
        }
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(USAGE)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(ALPHA)
            .present_mode(mode)
            .clipped(true);
        let overlay =
            Pipeline::overlay(&ctx.device, format.format, vk::ImageLayout::PRESENT_SRC_KHR)?;
        let loader = khr::swapchain::Device::new(ctx.instance(), &ctx.device);
        // SAFETY: No previous chain remains on this dedicated surface. All
        // capabilities above were queried for the selected physical device.
        let handle = match unsafe { loader.create_swapchain(&info, None) } {
            Ok(handle) => handle,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => return Ok(None),
            Err(e) => return Err(format!("creating Vulkan swapchain: {e}")),
        };
        let mut chain = Self {
            device: ctx.device.clone(),
            loader,
            handle,
            size,
            extent,
            overlay,
            format: format.format,
            targets: Vec::new(),
        };
        chain
            .create_targets(format.format)
            .map_err(|e| format!("creating Vulkan swapchain targets: {e}"))?;
        Ok(Some(chain))
    }

    fn create_targets(&mut self, format: vk::Format) -> Result<(), vk::Result> {
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        // SAFETY: One matching color attachment per swapchain image. Publish
        // each handle immediately so Drop covers intermediate failures too.
        unsafe {
            for image in self.loader.get_swapchain_images(self.handle)? {
                self.targets.push(Target::default());
                let target = self.targets.last_mut().unwrap();
                let view = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .format(format)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .subresource_range(range);
                target.view = self.device.create_image_view(&view, None)?;
                let views = [target.view];
                let info = vk::FramebufferCreateInfo::default()
                    .render_pass(self.overlay.render_pass())
                    .attachments(&views)
                    .width(self.extent.width)
                    .height(self.extent.height)
                    .layers(1);
                target.framebuffer = self.device.create_framebuffer(&info, None)?;
                target.finished = self
                    .device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_wildcard_selects_a_concrete_nonlinear_unorm_target() {
        let any = vk::SurfaceFormatKHR::default().format(vk::Format::UNDEFINED);
        assert_eq!(
            choose_format(&[any]).unwrap(),
            any.format(vk::Format::B8G8R8A8_UNORM)
        );
        assert!(
            choose_format(&[any.color_space(vk::ColorSpaceKHR::DISPLAY_P3_NONLINEAR_EXT)]).is_err()
        );
    }

    #[test]
    fn native_presentation_needs_more_than_library_copy_support() {
        let caps = vk::SurfaceCapabilitiesKHR::default()
            .supported_composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .supported_usage_flags(vk::ImageUsageFlags::TRANSFER_DST);
        assert!(!supports_target(&caps));
        let caps = caps.supported_usage_flags(vk::ImageUsageFlags::COLOR_ATTACHMENT);
        assert!(supports_target(&caps));
        assert!(!supports_target(
            &caps.supported_composite_alpha(vk::CompositeAlphaFlagsKHR::INHERIT)
        ));
    }

    #[test]
    fn raw_colors_need_unorm_even_when_srgb_is_listed_first() {
        let srgb = vk::SurfaceFormatKHR::default().format(vk::Format::B8G8R8A8_SRGB);
        let unorm = srgb.format(vk::Format::B8G8R8A8_UNORM);
        assert_eq!(choose_format(&[srgb, unorm]).unwrap(), unorm);
        assert!(choose_format(&[srgb]).is_err());
    }
}
