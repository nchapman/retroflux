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
        .ok_or_else(|| "Wayland Vulkan surface lacks a nonlinear UNORM color target".into())
}

impl Swapchain {
    pub fn new(entry: &Entry, ctx: &Context, size: (u32, u32)) -> Result<Self, String> {
        let surface = ctx.surface();
        let query = khr::surface::Instance::new(entry, ctx.instance());
        // SAFETY: This device and surface belong to the same live instance;
        // the negotiated family was checked for presentation support.
        let (caps, formats, modes) = unsafe {
            (
                query
                    .get_physical_device_surface_capabilities(ctx.gpu, surface)
                    .map_err(|e| e.to_string())?,
                query
                    .get_physical_device_surface_formats(ctx.gpu, surface)
                    .map_err(|e| e.to_string())?,
                query
                    .get_physical_device_surface_present_modes(ctx.gpu, surface)
                    .map_err(|e| e.to_string())?,
            )
        };
        let format = choose_format(&formats)?;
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
        let alpha = vk::CompositeAlphaFlagsKHR::OPAQUE;
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
        if extent.width == 0
            || extent.height == 0
            || !caps.supported_composite_alpha.contains(alpha)
            || !caps.supported_usage_flags.contains(usage)
        {
            return Err("unsupported Vulkan surface size, alpha or color attachment usage".into());
        }
        let mode = if modes.contains(&vk::PresentModeKHR::MAILBOX) {
            vk::PresentModeKHR::MAILBOX
        } else {
            vk::PresentModeKHR::FIFO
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
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(mode)
            .clipped(true);
        let overlay =
            Pipeline::overlay(&ctx.device, format.format, vk::ImageLayout::PRESENT_SRC_KHR)?;
        let loader = khr::swapchain::Device::new(ctx.instance(), &ctx.device);
        // SAFETY: No previous chain remains on this dedicated surface. All
        // capabilities above were queried for the selected physical device.
        let handle = unsafe { loader.create_swapchain(&info, None) }
            .map_err(|e| format!("creating Wayland swapchain: {e}"))?;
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
            .map_err(|e| format!("creating Wayland swapchain targets: {e}"))?;
        Ok(chain)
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
    fn raw_colors_need_unorm_even_when_srgb_is_listed_first() {
        let srgb = vk::SurfaceFormatKHR::default().format(vk::Format::B8G8R8A8_SRGB);
        let unorm = srgb.format(vk::Format::B8G8R8A8_UNORM);
        assert_eq!(choose_format(&[srgb, unorm]).unwrap(), unorm);
        assert!(choose_format(&[srgb]).is_err());
    }
}
