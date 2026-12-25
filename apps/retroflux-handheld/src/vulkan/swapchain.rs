//! wgpu 31 cannot wrap a VkSurfaceKHR supplied by SDL or KHR_display.
//! Keep the shared compositor, then copy on its own queue with no CPU pixels.
use std::sync::{Arc, OnceLock};

use ash::{khr, vk};
use retroflux_frontend::AppResult;
use retroflux_video::Presenter;
use wgpu::hal::api::Vulkan;

use super::Surface;

const COPY: vk::ImageUsageFlags = vk::ImageUsageFlags::TRANSFER_DST;
const IDENTITY: vk::SurfaceTransformFlagsKHR = vk::SurfaceTransformFlagsKHR::IDENTITY;
const OPAQUE: vk::CompositeAlphaFlagsKHR = vk::CompositeAlphaFlagsKHR::OPAQUE;

pub(super) struct Swapchain {
    pub surface: Surface,
    loader: khr::swapchain::Device,
    handle: vk::SwapchainKHR,
    raw: ash::Device,
    graphics: vk::Queue,
    acquired: vk::Semaphore,
    last: Option<wgpu::SubmissionIndex>,
    rebuild: bool,
    images: Vec<(vk::Image, vk::Semaphore)>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub(super) texture: wgpu::Texture,
    error: Arc<OnceLock<String>>,
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        self.release_images();
        // SAFETY: release_images drained the only queue.
        unsafe { self.raw.destroy_semaphore(self.acquired, None) }
    }
}

fn acquisition(
    result: Result<(u32, bool), vk::Result>,
    rebuild: &mut bool,
) -> Result<Option<u32>, vk::Result> {
    match result {
        Ok((index, suboptimal)) => {
            *rebuild = suboptimal;
            Ok(Some(index))
        }
        Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => Ok(None),
        Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
            *rebuild = true;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn image_count(caps: vk::SurfaceCapabilitiesKHR, extent: vk::Extent2D) -> AppResult<u32> {
    if !caps.supported_usage_flags.contains(COPY)
        || !caps.supported_transforms.contains(IDENTITY)
        || !caps.supported_composite_alpha.contains(OPAQUE)
        || !(caps.min_image_extent.width..=caps.max_image_extent.width).contains(&extent.width)
        || !(caps.min_image_extent.height..=caps.max_image_extent.height).contains(&extent.height)
        || (caps.current_extent.width != u32::MAX && caps.current_extent != extent)
    {
        return Err(format!("surface cannot present upright opaque copies at {extent:?}").into());
    }
    let count = caps.min_image_count.max(2);
    Ok(if caps.max_image_count == 0 {
        count
    } else {
        count.min(caps.max_image_count)
    })
}

impl Swapchain {
    pub fn new(surface: Surface, video: &Presenter, texture: wgpu::Texture) -> AppResult<Self> {
        let (device, queue, _) = video.gpu_context();
        let error = Arc::new(OnceLock::new());
        let errors = error.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            let _ = errors.set(e.to_string());
        }));
        // SAFETY: Borrow the presenter's device, keeping it alive for all raw uses.
        let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or("missing Vulkan device")?;
        let family = hal.queue_family_index();
        let raw = hal.raw_device().clone();
        let graphics = hal.raw_queue();
        let instance = hal.shared_instance().raw_instance();
        let loader = khr::swapchain::Device::new(instance, &raw);
        let gpu = surface.gpu;
        if hal.raw_physical_device() != gpu
            || !hal
                .enabled_device_extensions()
                .contains(&khr::swapchain::NAME)
        {
            return Err("Vulkan device cannot create swapchains".into());
        }
        // SAFETY: The surface and device were created on this instance. Check
        // the actual compositor queue, not just any present-capable family.
        unsafe {
            if !surface
                .loader
                .get_physical_device_surface_support(gpu, family, surface.handle)?
            {
                return Err("graphics queue cannot present to this surface".into());
            }
        }
        drop(hal);
        // SAFETY: Private device, retained until the chain is dropped.
        let acquired = unsafe { raw.create_semaphore(&Default::default(), None)? };
        let mut chain = Self {
            surface,
            loader,
            handle: vk::SwapchainKHR::null(),
            raw,
            graphics,
            acquired,
            last: None,
            rebuild: false,
            images: Vec::new(),
            device,
            queue,
            texture,
            error,
        };
        chain.configure()?;
        Ok(chain)
    }

    fn release_images(&mut self) {
        if self.handle == vk::SwapchainKHR::null() {
            return;
        }
        // SAFETY: No other submitters. As on desktop, a submit fence alone
        // doesn't cover the presentation engine's semaphore waits.
        unsafe {
            if let Err(error) = self.raw.device_wait_idle() {
                eprintln!("Cannot drain Vulkan swapchain: {error}");
                if error != vk::Result::ERROR_DEVICE_LOST {
                    // No proof of safe retirement; never free live resources.
                    std::process::abort();
                }
            }
            for (_, finished) in self.images.drain(..) {
                self.raw.destroy_semaphore(finished, None);
            }
            self.loader.destroy_swapchain(self.handle, None);
            self.handle = vk::SwapchainKHR::null();
            self.last = None;
        }
    }

    fn configure(&mut self) -> AppResult<()> {
        self.release_images();
        let surface = &self.surface;
        let texture = &self.texture;
        // SAFETY: Same retained instance, surface and presentation queue.
        let caps = unsafe {
            surface
                .loader
                .get_physical_device_surface_capabilities(surface.gpu, surface.handle)?
        };
        let extent = vk::Extent2D {
            width: texture.width(),
            height: texture.height(),
        };
        let format = match texture.format() {
            wgpu::TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
            wgpu::TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
            _ => return Err("unexpected compositor format".into()),
        };
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface.handle)
            .min_image_count(image_count(caps, extent)?)
            .image_format(format)
            .image_color_space(vk::ColorSpaceKHR::SRGB_NONLINEAR)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(COPY)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(IDENTITY)
            .composite_alpha(OPAQUE)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        // SAFETY: Surface format and capabilities were checked, FIFO is
        // mandatory. Each successful allocation is immediately owned by Drop.
        unsafe {
            self.handle = self.loader.create_swapchain(&info, None)?;
            for image in self.loader.get_swapchain_images(self.handle)? {
                let finished = self.raw.create_semaphore(&Default::default(), None)?;
                self.images.push((image, finished));
            }
        }
        self.rebuild = false;
        Ok(())
    }

    pub fn present(&mut self, before: impl FnOnce()) -> AppResult<bool> {
        if let Some(message) = self.error.get() {
            return Err(message.clone().into());
        }
        // Reuse the acquire semaphore only after the previous GPU wait
        // retired. An occluded FIFO must not stall event handling.
        if let Some(last) = &self.last {
            match self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(last.clone()),
                timeout: Some(std::time::Duration::from_millis(50)),
            }) {
                Ok(_) => self.last = None,
                Err(wgpu::PollError::Timeout) => return Ok(false),
                Err(error) => return Err(error.into()),
            }
        }
        if self.rebuild {
            self.configure()?;
        }
        // SAFETY: No pending wait or signal on this acquire semaphore.
        let result = unsafe {
            self.loader.acquire_next_image(
                self.handle,
                50_000_000,
                self.acquired,
                vk::Fence::null(),
            )
        };
        let Some(index) = acquisition(result, &mut self.rebuild)? else {
            return Ok(false);
        };
        let (image, finished) = self.images[index as usize];
        let commands = self.copy(image)?;
        // SAFETY: The event thread exclusively submits on the private queue.
        // The signal belongs to this acquired image and remains live until idle.
        let hal = unsafe { self.queue.as_hal::<Vulkan>() }.ok_or("missing Vulkan queue")?;
        hal.add_wait_semaphore(self.acquired, None, vk::PipelineStageFlags::TRANSFER);
        hal.add_signal_semaphore(finished, None);
        drop(hal);
        self.last = self.queue.submit(commands);
        if self.last.is_none() {
            // SAFETY: Cancel a signal not consumed by a failed submission
            // before Drop releases the image's semaphore.
            if let Some(hal) = unsafe { self.queue.as_hal::<Vulkan>() } {
                hal.remove_wait_semaphore(self.acquired);
                hal.remove_signal_semaphore(finished);
            }
            return Err("Vulkan copy submission failed".into());
        }
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&self.handle))
            .image_indices(std::slice::from_ref(&index));
        before();
        // SAFETY: The same queue just submitted the copy, transition and
        // matching signal. No concurrent submissions or queue ownership changes.
        match unsafe { self.loader.queue_present(self.graphics, &info) } {
            Ok(suboptimal) => {
                self.rebuild |= suboptimal;
                Ok(true)
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.rebuild = true;
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn copy(&self, image: vk::Image) -> AppResult<[wgpu::CommandBuffer; 2]> {
        let mut prepare = self.device.create_command_encoder(&Default::default());
        prepare.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: &self.texture,
                selector: None,
                state: wgpu::TextureUses::COPY_SRC,
            }),
        );
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        let region = vk::ImageCopy::default()
            .src_subresource(layers)
            .dst_subresource(layers)
            .extent(vk::Extent3D {
                width: self.texture.width(),
                height: self.texture.height(),
                depth: 1,
            });
        let barrier = vk::ImageMemoryBarrier::default()
            .image(image)
            .subresource_range(range)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let dst = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        // SAFETY: The preceding wgpu command buffer transitions the source
        // to COPY_SRC. Leave it there. Only the acquired, same-format image
        // changes layout in this dedicated raw command buffer.
        unsafe {
            let source = self
                .texture
                .as_hal::<Vulkan>()
                .ok_or("missing Vulkan texture")?
                .raw_handle();
            encoder.as_hal_mut::<Vulkan, _, _>(|raw| -> AppResult<()> {
                let cmd = raw.ok_or("missing Vulkan encoder")?.raw_handle();
                self.raw.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier
                        .new_layout(dst)
                        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
                );
                self.raw.cmd_copy_image(
                    cmd,
                    source,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    image,
                    dst,
                    &[region],
                );
                self.raw.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier
                        .old_layout(dst)
                        .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
                );
                Ok(())
            })?;
        }
        Ok([prepare.finish(), encoder.finish()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_and_stale_surfaces_do_not_end_playback() {
        for code in [
            vk::Result::TIMEOUT,
            vk::Result::NOT_READY,
            vk::Result::ERROR_OUT_OF_DATE_KHR,
        ] {
            let mut rebuild = false;
            assert_eq!(acquisition(Err(code), &mut rebuild).unwrap(), None);
            assert_eq!(rebuild, code == vk::Result::ERROR_OUT_OF_DATE_KHR);
        }
        assert!(acquisition(Err(vk::Result::ERROR_DEVICE_LOST), &mut false).is_err());
        let mut rebuild = false;
        assert_eq!(acquisition(Ok((2, true)), &mut rebuild).unwrap(), Some(2));
        assert!(rebuild);
    }

    #[test]
    fn require_real_panel_extent_and_copy_support_and_respect_image_limit() {
        let extent = vk::Extent2D {
            width: 640,
            height: 480,
        };
        let caps = vk::SurfaceCapabilitiesKHR::default()
            .min_image_count(2)
            .current_extent(extent)
            .max_image_extent(extent)
            .supported_usage_flags(COPY)
            .supported_transforms(IDENTITY)
            .supported_composite_alpha(OPAQUE);
        assert_eq!(image_count(caps, extent).unwrap(), 2);
        assert_eq!(
            image_count(caps.min_image_count(1).max_image_count(1), extent).unwrap(),
            1
        );
        assert!(
            image_count(
                caps.supported_usage_flags(vk::ImageUsageFlags::COLOR_ATTACHMENT),
                extent
            )
            .is_err()
        );
        assert!(image_count(caps.current_extent(vk::Extent2D::default()), extent).is_err());
    }
}
