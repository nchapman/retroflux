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
    family: u32,
    acquired: vk::Semaphore,
    last: Option<wgpu::SubmissionIndex>,
    recovery: Recovery,
    images: Vec<(vk::Image, vk::Semaphore)>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub(super) texture: wgpu::Texture,
    error: Arc<OnceLock<String>>,
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        let _ = self.release_images();
        // SAFETY: release_images drained the only queue.
        unsafe { self.raw.destroy_semaphore(self.acquired, None) }
    }
}

// Allow one replacement between successful presents. A permanently
// disconnected display must not spin the SDL thread creating surfaces.
#[derive(Default, PartialEq)]
enum SurfaceState {
    #[default]
    Live,
    Lost,
    Replaced,
}

#[derive(Default)]
struct Recovery {
    surface: SurfaceState,
    rebuild: bool,
    suboptimal: bool,
    retry: bool,
}

impl Recovery {
    fn take_retry(&mut self) -> bool {
        std::mem::take(&mut self.retry)
    }

    fn missed(&mut self) -> AppResult<bool> {
        self.retry = true;
        Ok(false)
    }

    fn replace_surface(&mut self, replace: impl FnOnce() -> AppResult<()>) -> AppResult<()> {
        if self.surface == SurfaceState::Lost {
            replace()?;
            self.surface = SurfaceState::Replaced;
        }
        Ok(())
    }

    fn surface_lost(&mut self) -> AppResult<bool> {
        if self.surface != SurfaceState::Live {
            return Err("replacement Vulkan surface lost before first present".into());
        }
        self.surface = SurfaceState::Lost;
        self.rebuild = true;
        self.missed()
    }

    fn presented(
        &mut self,
        acquired_suboptimal: bool,
        result: Result<bool, vk::Result>,
        notify: impl FnOnce(),
    ) -> AppResult<bool> {
        match result {
            Ok(suboptimal) => {
                // Some WSI implementations report SUBOPTIMAL indefinitely.
                // Rearm only after an entirely optimal acquire/present pair.
                self.surface = SurfaceState::Live;
                let suboptimal = acquired_suboptimal || suboptimal;
                self.rebuild = suboptimal && !self.suboptimal;
                self.suboptimal = suboptimal;
                notify();
                Ok(true)
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.rebuild = true;
                self.missed()
            }
            Err(vk::Result::ERROR_SURFACE_LOST_KHR) => self.surface_lost(),
            Err(error) => Err(error.into()),
        }
    }
}

fn acquire(
    rebuild: &mut bool,
    mut attempt: impl FnMut(bool) -> AppResult<(u32, bool)>,
) -> AppResult<Option<(u32, bool)>> {
    // A changing surface can invalidate even a brand new chain. Retry
    // once here, then leave the next rebuild to the host's next redraw.
    for _ in 0..2 {
        match attempt(std::mem::take(rebuild)) {
            Ok(image) => return Ok(Some(image)),
            Err(error) => match error.downcast_ref::<vk::Result>() {
                Some(&vk::Result::TIMEOUT | &vk::Result::NOT_READY) => return Ok(None),
                Some(&vk::Result::ERROR_OUT_OF_DATE_KHR) => *rebuild = true,
                _ => return Err(error),
            },
        }
    }
    Ok(None)
}

// DEVICE_LOST retires work for destruction but never permits reuse.
fn retire(mut wait: impl FnMut() -> Result<(), vk::Result>) -> Result<(), vk::Result> {
    for _ in 0..2 {
        match wait() {
            result @ (Ok(()) | Err(vk::Result::ERROR_DEVICE_LOST)) => return result,
            Err(error) => eprintln!("waiting for Vulkan retirement: {error}"),
        }
    }
    std::process::abort();
}

fn submit_acquired<T>(
    draw: impl FnOnce() -> AppResult<bool>,
    submit: impl FnOnce() -> AppResult<T>,
    drain: impl FnOnce() -> Result<(), vk::Result>,
) -> AppResult<Option<T>> {
    let result = draw().and_then(|ready| ready.then(submit).transpose());
    if !matches!(result, Ok(Some(_))) {
        drain()?;
    }
    result
}

fn image_count(caps: vk::SurfaceCapabilitiesKHR, extent: vk::Extent2D) -> AppResult<u32> {
    // WSI can beat the SDL minimize event. Defer rebuilding just as for a
    // stale acquire (RetroArch 69a4f0e, vulkan_common.c:1970).
    if caps.current_extent.width == 0 || caps.current_extent.height == 0 {
        return Err(vk::Result::ERROR_OUT_OF_DATE_KHR.into());
    }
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
        // An uncaptured error can invalidate the composition itself. Don't
        // present stale pixels or retry it as a transient WSI miss.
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
            family,
            acquired,
            last: None,
            recovery: Recovery::default(),
            images: Vec::new(),
            device,
            queue,
            texture,
            error,
        };
        chain.configure()?;
        Ok(chain)
    }

    fn release_images(&mut self) -> Result<(), vk::Result> {
        if self.handle == vk::SwapchainKHR::null() {
            return Ok(());
        }
        // SAFETY: No other submitters. As on desktop, a submit fence alone
        // doesn't cover the presentation engine's semaphore waits. Device
        // idle has no timeout: a wedged driver can still stall teardown.
        unsafe {
            let idle = retire(|| self.raw.device_wait_idle());
            for (_, finished) in self.images.drain(..) {
                self.raw.destroy_semaphore(finished, None);
            }
            self.loader.destroy_swapchain(self.handle, None);
            self.handle = vk::SwapchainKHR::null();
            self.last = None;
            idle
        }
    }

    fn configure(&mut self) -> AppResult<()> {
        self.release_images()?;
        self.recovery.replace_surface(|| {
            let size = (self.texture.width(), self.texture.height());
            self.surface.recreate(size, self.family)?;
            self.surface.choose_format(Some(self.texture.format()))?;
            Ok(())
        })?;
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
        Ok(())
    }

    #[cfg(all(test, feature = "parity"))]
    pub fn lose_surface(&mut self) {
        self.recovery
            .presented(false, Err(vk::Result::ERROR_SURFACE_LOST_KHR), || panic!())
            .unwrap();
    }

    pub fn take_retry(&mut self) -> bool {
        self.recovery.take_retry()
    }

    pub fn present(
        &mut self,
        draw: impl FnOnce() -> AppResult<bool>,
        notify: impl FnOnce(),
    ) -> AppResult<bool> {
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
                Err(wgpu::PollError::Timeout) => return self.recovery.missed(),
                Err(error) => return Err(error.into()),
            }
        }
        let mut rebuild = self.recovery.rebuild;
        let image = acquire(&mut rebuild, |configure| {
            if configure {
                self.configure()?;
            }
            // SAFETY: No pending wait or signal on this acquire semaphore.
            Ok(unsafe {
                self.loader.acquire_next_image(
                    self.handle,
                    50_000_000,
                    self.acquired,
                    vk::Fence::null(),
                )?
            })
        });
        self.recovery.rebuild = rebuild;
        let (index, suboptimal) = match image {
            Ok(Some(image)) => image,
            Ok(None) => return self.recovery.missed(),
            Err(error)
                if error.downcast_ref::<vk::Result>()
                    == Some(&vk::Result::ERROR_SURFACE_LOST_KHR) =>
            {
                return self.recovery.surface_lost();
            }
            Err(error) => return Err(error),
        };

        // No release-images extension: retire the chain if the acquired
        // image never makes it to present, including on composition errors.
        self.recovery.rebuild = true;
        let (image, finished) = self.images[index as usize];
        let submission = submit_acquired(
            draw,
            || self.submit(image, finished),
            || self.drain_acquire(),
        )?;
        let Some(submission) = submission else {
            return Ok(false);
        };
        self.last = Some(submission);
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&self.handle))
            .image_indices(std::slice::from_ref(&index));
        // SAFETY: The same queue just submitted the copy, transition and
        // matching signal. No concurrent submissions or queue ownership changes.
        let result = unsafe { self.loader.queue_present(self.graphics, &info) };
        self.recovery.presented(suboptimal, result, notify)
    }

    fn submit(
        &self,
        image: vk::Image,
        finished: vk::Semaphore,
    ) -> AppResult<wgpu::SubmissionIndex> {
        let commands = self.copy(image)?;
        if let Some(message) = self.error.get() {
            return Err(message.clone().into());
        }
        // SAFETY: The event thread exclusively submits on the private queue.
        // The signal belongs to this acquired image and remains live until idle.
        let hal = unsafe { self.queue.as_hal::<Vulkan>() }.ok_or("missing Vulkan queue")?;
        hal.add_wait_semaphore(self.acquired, None, vk::PipelineStageFlags::TRANSFER);
        hal.add_signal_semaphore(finished, None);
        drop(hal);
        if let Some(submission) = self.queue.submit(commands) {
            Ok(submission)
        } else {
            // SAFETY: Cancel a signal not consumed by a failed submission
            // before Drop releases the image's semaphore.
            if let Some(hal) = unsafe { self.queue.as_hal::<Vulkan>() } {
                hal.remove_wait_semaphore(self.acquired);
                hal.remove_signal_semaphore(finished);
            }
            Err("Vulkan copy submission failed".into())
        }
    }

    fn drain_acquire(&self) -> Result<(), vk::Result> {
        // Device idle alone does not cover a pending WSI acquire signal.
        // Even when wgpu consumed its pending-wait list, a None result means
        // no submission started. Consume that binary signal exactly once.
        let stages = [vk::PipelineStageFlags::TRANSFER];
        let wait = vk::SubmitInfo::default()
            .wait_semaphores(std::slice::from_ref(&self.acquired))
            .wait_dst_stage_mask(&stages);
        // SAFETY: The event thread owns the queue. Only an unsubmitted
        // acquisition reaches here; the fence covers the wait-only submit.
        unsafe {
            let result = self
                .raw
                .create_fence(&Default::default(), None)
                .and_then(|fence| {
                    let result = self
                        .raw
                        .queue_submit(self.graphics, &[wait], fence)
                        .and_then(|()| {
                            // Retry only the wait, never resubmit the binary semaphore.
                            retire(|| self.raw.wait_for_fences(&[fence], true, 2_500_000_000))
                        });
                    if result.is_ok() || result == Err(vk::Result::ERROR_DEVICE_LOST) {
                        self.raw.destroy_fence(fence, None);
                    }
                    result
                });
            if let Err(error) = result
                && error != vk::Result::ERROR_DEVICE_LOST
            {
                // Fence creation or submission failed. No proof of safe retirement.
                eprintln!("Cannot drain Vulkan acquisition: {error}");
                std::process::abort();
            }
            result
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
    fn drain_each_abandoned_acquisition_but_not_submitted_work() {
        let mut drains = 0;
        for draw in [Ok(false), Err("draw failed".into())] {
            let _ = submit_acquired::<()>(
                || draw,
                || panic!(),
                || {
                    drains += 1;
                    Ok(())
                },
            );
        }
        for error in ["record failed", "submit failed"] {
            let result = submit_acquired::<()>(
                || Ok(true),
                || Err(error.into()),
                || {
                    drains += 1;
                    Ok(())
                },
            );
            assert_eq!(result.unwrap_err().to_string(), error);
        }
        assert_eq!(drains, 4);
        let lost = submit_acquired::<()>(
            || Ok(false),
            || panic!(),
            || Err(vk::Result::ERROR_DEVICE_LOST),
        );
        assert!(lost.is_err());
        assert_eq!(
            submit_acquired(|| Ok(true), || Ok(42), || panic!()).unwrap(),
            Some(42)
        );
    }

    #[test]
    fn retry_only_one_stale_acquisition_and_defer_busy_surfaces() {
        for code in [
            vk::Result::TIMEOUT,
            vk::Result::NOT_READY,
            vk::Result::ERROR_OUT_OF_DATE_KHR,
        ] {
            let mut rebuild = false;
            let mut attempts = Vec::new();
            let image = acquire(&mut rebuild, |configure| {
                attempts.push(configure);
                Err(code.into())
            })
            .unwrap();
            assert_eq!(image, None);
            if code == vk::Result::ERROR_OUT_OF_DATE_KHR {
                assert_eq!(attempts, [false, true]);
                assert!(rebuild);
            } else {
                assert_eq!(attempts, [false]);
                assert!(!rebuild);
            }
        }
        assert!(acquire(&mut false, |_| Err(vk::Result::ERROR_DEVICE_LOST.into())).is_err());
        let image = acquire(&mut false, |configure| {
            if configure {
                Ok((2, true))
            } else {
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR.into())
            }
        })
        .unwrap();
        assert_eq!(image, Some((2, true)));
    }

    #[test]
    fn failed_surface_validation_never_allows_a_swapchain_on_the_bad_handle() {
        let mut recovery = Recovery::default();
        recovery.surface_lost().unwrap();
        assert!(
            recovery
                .replace_surface(|| Err("unsupported queue".into()))
                .is_err()
        );
        assert!(recovery.surface == SurfaceState::Lost);
        recovery.replace_surface(|| Ok(())).unwrap();
        assert!(recovery.surface == SurfaceState::Replaced);
    }

    #[test]
    fn surface_loss_retries_without_counting_a_present_but_device_loss_is_fatal() {
        let mut recovery = Recovery::default();
        assert!(
            !recovery
                .presented(false, Err(vk::Result::ERROR_SURFACE_LOST_KHR), || panic!())
                .unwrap()
        );
        assert!(recovery.take_retry());
        recovery.surface = SurfaceState::Replaced;
        assert!(recovery.surface_lost().is_err());
        recovery.presented(false, Ok(false), || {}).unwrap();
        assert!(recovery.surface_lost().is_ok());
        assert!(
            recovery
                .presented(false, Err(vk::Result::ERROR_DEVICE_LOST), || panic!())
                .is_err()
        );
    }

    #[test]
    fn a_later_success_does_not_consume_the_hosts_retry() {
        let mut recovery = Recovery::default();
        assert!(!recovery.take_retry());
        recovery
            .presented(false, Err(vk::Result::ERROR_OUT_OF_DATE_KHR), || panic!())
            .unwrap();
        recovery.presented(false, Ok(false), || {}).unwrap();
        assert!(recovery.take_retry());
        assert!(!recovery.take_retry());
    }

    #[test]
    fn rebuild_once_per_suboptimal_run_and_notify_only_success() {
        let mut recovery = Recovery::default();
        let mut calls = 0;
        for (acquired, presented, rebuild) in [
            (true, false, true),
            (true, false, false),
            (false, true, false),
            (false, false, false),
            (false, true, true),
        ] {
            assert!(
                recovery
                    .presented(acquired, Ok(presented), || calls += 1)
                    .unwrap()
            );
            assert_eq!(std::mem::take(&mut recovery.rebuild), rebuild);
        }
        assert!(
            !recovery
                .presented(false, Err(vk::Result::ERROR_OUT_OF_DATE_KHR), || calls += 1)
                .unwrap()
        );
        assert!(recovery.rebuild);
        assert!(
            recovery
                .presented(false, Err(vk::Result::ERROR_DEVICE_LOST), || calls += 1)
                .is_err()
        );
        assert_eq!(calls, 5);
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
        for current in [vk::Extent2D::default(), vk::Extent2D { width: 0, ..extent }] {
            let mut rebuild = true;
            let image = acquire(&mut rebuild, |_| {
                image_count(caps.current_extent(current), extent)?;
                panic!("cannot acquire a minimized surface")
            });
            assert_eq!(image.unwrap(), None);
            assert!(rebuild, "restore must configure a new chain");
        }
        assert!(
            image_count(
                caps.current_extent(vk::Extent2D {
                    width: 320,
                    ..extent
                }),
                extent
            )
            .is_err()
        );
    }
}
