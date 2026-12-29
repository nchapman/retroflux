//! Direct presentation on the negotiated core device. As in RetroArch 1.22.2
//! (69a4f0e, gfx/drivers/vulkan.c), append our draw to the core's submission.
//! Virtual sync slots rotate independently of the compositor's buffer order.

use std::sync::Arc;

use ash::{Device, Entry, vk};
use retroflux_video::surface::{Rebuild, Recovery, Redraw, vulkan, vulkan_error};

use super::super::NativeWindow;
use super::context::Context;
use super::frame::{Frame, SLOTS, Shared, Source, acquired, finish_refresh};
use super::readback::Readback;
use crate::loader::native::ViewportLimits;

use pipeline::Pipeline;
use scene::{Output, Scene};
use swapchain::Swapchain;
use texture::Upload;

mod pipeline;
mod scene;
pub(super) mod swapchain;
mod texture;

const RGBA: vk::Format = vk::Format::R8G8B8A8_UNORM;
// UI redraws never borrow the core's current sync slot or advance its index.
const REDRAW: usize = SLOTS as usize;
const SLOT_COUNT: usize = REDRAW + 1;

#[derive(Clone, Copy)]
struct Fresh {
    extent: vk::Extent2D,
    flip: bool,
}

struct Slot {
    scene: Scene,
    upload: Option<Upload>,
    commands: Readback,
    available: vk::Semaphore,
}

pub(super) struct Presenter {
    entry: &'static Entry,
    device: Device,
    queue: vk::Queue,
    shared: Arc<Shared>,
    window: NativeWindow,
    scene: Scene,
    normalize: Pipeline,
    limits: ViewportLimits,
    slots: Vec<Slot>,
    chain: Option<Swapchain>,
    recovery: Recovery,
    redraw: Redraw,
    suboptimal: bool,
    missed: bool,
    #[cfg(test)]
    pub(super) acquire_errors: std::collections::VecDeque<vk::Result>,
}

impl Drop for Presenter {
    fn drop(&mut self) {
        let _ = self.drain();
        for slot in &self.slots {
            // SAFETY: Every acquisition wait has retired, including on resize.
            unsafe { self.device.destroy_semaphore(slot.available, None) };
        }
    }
}

impl Presenter {
    pub fn new(
        entry: &'static Entry,
        ctx: &Context,
        window: NativeWindow,
        shared: Arc<Shared>,
    ) -> Result<Self, String> {
        let mut recovery = Recovery::default();
        let chain = if let Some(size) = window.drawable_size() {
            recovery
                .acquire(
                    |work| {
                        if work == Rebuild::Surface {
                            ctx.recreate_surface(entry)?;
                        }
                        Swapchain::try_create(entry, ctx, size)
                    },
                    |error| vulkan_error(error.as_ref()),
                )
                .map_err(|e| e.to_string())?
                .flatten()
        } else {
            None
        };
        // SAFETY: Query the physical device selected by this live context.
        let limits = unsafe { ctx.instance().get_physical_device_properties(ctx.gpu) }.limits;
        let mut output = Self {
            limits: ViewportLimits {
                output: limits.max_viewport_dimensions,
                intermediate: [
                    limits
                        .max_framebuffer_width
                        .min(limits.max_viewport_dimensions[0]),
                    limits
                        .max_framebuffer_height
                        .min(limits.max_viewport_dimensions[1]),
                ]
                .map(|n| n.min(limits.max_image_dimension2_d)),
            },
            entry,
            device: ctx.device.clone(),
            queue: ctx.queue,
            shared,
            chain,
            window,
            scene: Scene::default(),
            normalize: Pipeline::normalize(&ctx.device)?,
            slots: Vec::with_capacity(SLOT_COUNT),
            recovery,
            redraw: Redraw::default(),
            suboptimal: false,
            missed: false,
            #[cfg(test)]
            acquire_errors: Default::default(),
        };
        for _ in 0..SLOT_COUNT {
            let commands = Readback::new(ctx)?;
            // SAFETY: Fresh binary semaphore for this virtual slot only.
            let available = unsafe {
                ctx.device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            }
            .map_err(|e| format!("creating Vulkan acquire semaphore: {e}"))?;
            output.slots.push(Slot {
                scene: Scene::default(),
                upload: None,
                commands,
                available,
            });
        }
        Ok(output)
    }

    pub fn drain(&self) -> Result<(), &'static str> {
        let mut result = Ok(());
        for slot in &self.slots {
            result = result.and(slot.commands.wait(&self.shared));
        }
        // Submit fences cover the core's resources, not WSI's semaphore waits.
        self.shared.with_queue(|| {
            // SAFETY: The single negotiated queue is externally synchronized.
            super::context::retire(|| unsafe { self.device.queue_wait_idle(self.queue) })
        })?;
        result
    }

    pub fn retire_next(&self) -> Result<(), &'static str> {
        self.slots[self.shared.next_index() as usize]
            .commands
            .wait(&self.shared)
    }

    fn acquire(
        &mut self,
        ctx: &Context,
        slot: usize,
    ) -> Result<Option<u32>, Box<dyn std::error::Error>> {
        let Some(size) = self.window.drawable_size() else {
            // Still submit core work and retain the frame for restoration.
            return Ok(None);
        };
        let mut recovery = std::mem::take(&mut self.recovery);
        let result = recovery.acquire(
            |work| self.try_acquire(ctx, slot, size, work),
            |error| vulkan_error(error.as_ref()),
        );
        self.recovery = recovery;
        result.map(Option::flatten)
    }

    fn try_acquire(
        &mut self,
        ctx: &Context,
        slot: usize,
        size: (u32, u32),
        work: Rebuild,
    ) -> Result<Option<u32>, Box<dyn std::error::Error>> {
        if work != Rebuild::None || self.chain.as_ref().is_none_or(|chain| chain.size != size) {
            if let Err(error) = self.drain() {
                if error == super::context::DEVICE_LOST {
                    return Err(vk::Result::ERROR_DEVICE_LOST.into());
                }
                return Err(error.into());
            }
            // A resize can happen while paused. Don't keep superseded targets
            // alive in dormant core slots; the current scene stays independent.
            for slot in &mut self.slots {
                slot.scene = Scene::default();
                slot.upload = None;
            }
            self.chain = None;
            if work == Rebuild::Surface {
                ctx.recreate_surface(self.entry)?;
            }
            self.chain = Swapchain::try_create(self.entry, ctx, size).map_err(|error| {
                // Pipeline/target creation can erase the raw result. The old
                // chain is drained; check for loss before recovering core work.
                if !error.is::<vk::Result>()
                    && self.shared.with_queue(|| {
                        // SAFETY: The negotiated queue is externally synchronized.
                        unsafe { self.device.queue_wait_idle(self.queue) }
                    }) == Err(vk::Result::ERROR_DEVICE_LOST)
                {
                    retroflux_core::log!("Rebuilding Vulkan swapchain: {error}");
                    return Box::new(vk::Result::ERROR_DEVICE_LOST) as Box<dyn std::error::Error>;
                }
                error
            })?;
        }
        let Some(chain) = self.chain.as_ref() else {
            return Ok(None);
        };
        // A paused redraw may be the only wake for a menu change. Allow a
        // display interval or two, still bounding the wait on an occluded FIFO.
        let timeout = if slot == REDRAW {
            50_000_000
        } else {
            4_000_000
        };
        let acquire = || {
            // SAFETY: The slot's submit fence has retired its previous acquire wait.
            unsafe {
                chain.loader.acquire_next_image(
                    chain.handle,
                    timeout,
                    self.slots[slot].available,
                    vk::Fence::null(),
                )
            }
        };
        #[cfg(test)]
        let result = self.acquire_errors.pop_front().map_or_else(acquire, Err);
        #[cfg(not(test))]
        let result = acquire();
        let (index, suboptimal) = result?;
        self.suboptimal = suboptimal;
        Ok(Some(index))
    }

    pub fn capture(
        &self,
        ctx: &Context,
        commands: &mut Readback,
    ) -> Result<Option<crate::loader::native::Capture>, &'static str> {
        self.scene.capture(ctx, &self.shared, commands)
    }

    pub fn invalidate_frame(&mut self) {
        // Submission slots retain their own scene references until retirement.
        self.scene.invalidate_frame();
        self.missed = false;
    }

    /// A repeat normally needs no new swap. If the last draw missed the
    /// panel, retry the retained image, never the core's commands or waits.
    pub fn repeat(&mut self, ctx: &Context) -> Result<(), &'static str> {
        if self.missed {
            self.redraw(ctx)?;
        }
        self.retire_next()
    }

    pub fn redraw(&mut self, ctx: &Context) -> Result<(), &'static str> {
        // Restoration requests a new draw. Don't retry a paused UI swap
        // (or wake the host for it) while there is no drawable.
        if self.window.drawable_size().is_none() {
            return Ok(());
        }
        if self.render(ctx, REDRAW, Frame::default(), None)? {
            // A resize may invalidate the image between acquire and present.
            // Retry a one-shot UI change once, without consuming core work.
            self.render(ctx, REDRAW, Frame::default(), None)?;
        }
        if self.missed && self.window.drawable_size().is_some() {
            self.redraw.missed();
            if self.redraw.take() {
                self.window.request_redraw();
            }
        }
        Ok(())
    }

    pub fn present(
        &mut self,
        ctx: &Context,
        frame: Frame,
        size: (u32, u32),
        flip: bool,
    ) -> Result<(), &'static str> {
        let index = self.shared.index() as usize;
        let result = self
            .render(
                ctx,
                index,
                frame,
                Some(Fresh {
                    extent: vk::Extent2D {
                        width: size.0,
                        height: size.1,
                    },
                    flip,
                }),
            )
            .and_then(|_| self.retire_next());
        finish_refresh(result, || self.slots[index].commands.wait(&self.shared))
    }

    // True only if presentation lost a race with swapchain invalidation.
    fn render(
        &mut self,
        ctx: &Context,
        index: usize,
        frame: Frame,
        fresh: Option<Fresh>,
    ) -> Result<bool, &'static str> {
        // Core slots retire before publication. Redraw uses its own slot.
        self.slots[index].commands.wait(&self.shared)?;
        let (image, mut frame) = acquired(self.acquire(ctx, index), frame, |frame| {
            self.slots[index]
                .commands
                .submit_native(ctx, &self.shared, frame, None)
        })?;
        self.missed = true;
        if image.is_some() {
            frame.waits.push(self.slots[index].available);
        } else if fresh.is_none() {
            return Ok(false);
        }
        if let Err(error) = self.record(ctx, index, image, &mut frame, fresh) {
            // Consume any acquisition, valid core commands and signals even
            // on rejection. Recreate before reusing an unpresented image.
            self.recovery.abandon();
            if let Err(failure) =
                self.slots[index]
                    .commands
                    .submit_native(ctx, &self.shared, frame, None)
            {
                retroflux_core::log!("Retiring rejected Vulkan frame: {failure}");
            }
            return Err(error);
        }
        let slot = &self.slots[index];
        // Only reacquiring THIS image lets us signal this semaphore again.
        let finished = image.map(|i| self.chain.as_ref().unwrap().targets[i as usize].finished);
        if let Err(error) = slot
            .commands
            .submit_native(ctx, &self.shared, frame, finished)
        {
            self.recovery.abandon();
            return Err(error);
        }
        self.scene = slot.scene.clone();
        let (Some(image), Some(finished)) = (image, finished) else {
            return Ok(false);
        };
        self.present_image(image, finished).inspect_err(|_| {
            // A rejected present may not have consumed the finished signal.
            self.recovery.abandon();
        })
    }

    fn record(
        &mut self,
        ctx: &Context,
        index: usize,
        image: Option<u32>,
        frame: &mut Frame,
        fresh: Option<Fresh>,
    ) -> Result<(), &'static str> {
        if let Some(fresh) = fresh {
            super::check_dimensions(fresh.extent.width, fresh.extent.height)?;
            frame
                .source
                .ok_or("Vulkan frame without set_image")?
                .validate_native(ctx.family)?;
        }
        let slot = &mut self.slots[index];
        // The slot is retired before publication (or explicitly above
        // for UI). Keep old GPU resources alive only in in-flight slots.
        slot.scene = self.scene.clone();
        let cmd = slot.commands.begin()?;
        if let Some(fresh) = fresh {
            // SAFETY: The validated view is held by this core sync slot.
            // Its commands/waits and our draw share a single submission.
            unsafe {
                slot.scene.normalize(
                    ctx,
                    cmd,
                    index,
                    &self.normalize,
                    frame.source.unwrap(),
                    fresh,
                )?
            };
        }
        if let Some(image) = image {
            let chain = self.chain.as_ref().unwrap();
            let extent = chain.extent;
            let viewport = slot.scene.frame_size().map_or(extent.into(), |size| {
                let (x, y, width, height) =
                    self.window
                        .viewport((extent.width, extent.height), size, self.limits);
                vk::Rect2D {
                    offset: vk::Offset2D { x, y },
                    extent: vk::Extent2D { width, height },
                }
            });
            // A valid swapchain can still be smaller than the logical picture.
            if viewport.extent.width > self.limits.output[0]
                || viewport.extent.height > self.limits.output[1]
            {
                return Err("unsupported Vulkan viewport dimensions");
            }
            let output = Output {
                rotation: self.window.rotation(),
                overlay: &chain.overlay,
                format: chain.format,
                layout: vk::ImageLayout::PRESENT_SRC_KHR,
                extent,
                viewport,
                framebuffer: chain.targets[image as usize].framebuffer,
            };
            // SAFETY: Wait on this acquisition and keep both the scene
            // and the chain alive at least until this slot's fence.
            let rejected = unsafe {
                slot.scene.compose(
                    ctx,
                    cmd,
                    index,
                    &mut slot.upload,
                    &self.window.composition(),
                    output,
                )?
            };
            if rejected {
                self.window.reject_effect();
            }
        }
        // SAFETY: Recording succeeded with all render passes closed.
        unsafe { self.device.end_command_buffer(cmd) }
            .map_err(|_| "recording Vulkan presentation")?;
        frame.commands.push(cmd);
        Ok(())
    }

    fn present_image(&mut self, image: u32, finished: vk::Semaphore) -> Result<bool, &'static str> {
        let chain = self.chain.as_ref().unwrap();
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&chain.handle))
            .image_indices(std::slice::from_ref(&image));
        let (call, result) = self.shared.with_queue(|| {
            let call = std::time::Instant::now();
            // SAFETY: The negotiated queue supports this surface. The draw transitions
            // the acquired image to PRESENT_SRC_KHR before signaling finished.
            (call, unsafe {
                chain.loader.queue_present(self.queue, &info)
            })
        });
        // A fixed panel can stay suboptimal indefinitely. Rebuild it only
        // for an actual resize or invalidation, not a successful swap.
        let result = result.map(|suboptimal| {
            (self.suboptimal || suboptimal) && self.window.handheld_surface().is_none()
        });
        let shown = self.recovery.presented(result, vulkan).map_err(|error| {
            retroflux_core::log!("Hardware video: {error}");
            "presenting Vulkan swapchain image"
        })?;
        if shown {
            self.missed = false;
            self.redraw.presented();
            self.window.presented(call);
        }
        Ok(!shown)
    }
}

impl Source {
    fn validate_native(self, family: u32) -> Result<(), &'static str> {
        self.validate_image(family)?;
        if self.view == vk::ImageView::null()
            || self.view_type != vk::ImageViewType::TYPE_2D
            || !matches!(
                self.format,
                vk::Format::R8G8B8A8_UNORM
                    | vk::Format::R8G8B8A8_SRGB
                    | vk::Format::B8G8R8A8_UNORM
                    | vk::Format::B8G8R8A8_SRGB
            )
        {
            return Err("native Vulkan requires a sampled 2D RGBA8 or BGRA8 view");
        }
        Ok(())
    }
}
