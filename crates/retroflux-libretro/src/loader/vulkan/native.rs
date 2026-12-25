//! Direct presentation on the negotiated core device. As in RetroArch 1.22.2
//! (69a4f0e, gfx/drivers/vulkan.c), append our draw to the core's submission.
//! Virtual sync slots rotate independently of the compositor's buffer order.

use std::sync::Arc;

use ash::{Device, Entry, vk};

use super::super::NativeWindow;
use super::context::Context;
use super::frame::{Frame, SLOTS, Shared, Source};
use super::readback::Readback;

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
    aspect: Option<f32>,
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
    slots: Vec<Slot>,
    chain: Option<Swapchain>,
    outdated: bool,
    surface: SurfaceState,
    missed: bool,
    #[cfg(test)]
    pub(super) acquire_error: Option<vk::Result>,
}

#[derive(PartialEq)]
enum SurfaceState {
    Live,
    Lost,
    Replaced,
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
        let mut output = Self {
            entry,
            device: ctx.device.clone(),
            queue: ctx.queue,
            shared,
            chain: window
                .drawable_size()
                .map_or(Ok(None), |size| Swapchain::try_create(entry, ctx, size))?,
            window,
            scene: Scene::default(),
            normalize: Pipeline::normalize(&ctx.device)?,
            slots: Vec::with_capacity(SLOT_COUNT),
            outdated: false,
            surface: SurfaceState::Live,
            missed: false,
            #[cfg(test)]
            acquire_error: None,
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

    fn lost_surface(&mut self) -> Result<(), &'static str> {
        if self.surface != SurfaceState::Live {
            return Err("replacement Vulkan surface lost before first present");
        }
        self.surface = SurfaceState::Lost;
        self.outdated = true;
        Ok(())
    }

    pub fn retire_next(&self) -> Result<(), &'static str> {
        self.slots[self.shared.next_index() as usize]
            .commands
            .wait(&self.shared)
    }

    fn acquire(&mut self, ctx: &Context, slot: usize) -> Result<Option<u32>, &'static str> {
        let Some(size) = self.window.drawable_size() else {
            // Still submit core work and retain the frame for restoration.
            return Ok(None);
        };
        if self.outdated || self.chain.as_ref().is_none_or(|chain| chain.size != size) {
            self.drain()?;
            // A resize can happen while paused. Don't keep superseded targets
            // alive in dormant core slots; the current scene stays independent.
            for slot in &mut self.slots {
                slot.scene = Scene::default();
                slot.upload = None;
            }
            self.chain = None;
            if self.surface == SurfaceState::Lost {
                ctx.recreate_surface(self.entry).map_err(|e| {
                    eprintln!("Hardware video: {e}");
                    "recreating Vulkan surface"
                })?;
                self.surface = SurfaceState::Replaced;
            }
            self.chain = Swapchain::try_create(self.entry, ctx, size).map_err(|e| {
                eprintln!("Hardware video: {e}");
                "recreating Vulkan swapchain"
            })?;
            self.outdated = false;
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
        let result = self.acquire_error.take().map_or_else(acquire, Err);
        #[cfg(not(test))]
        let result = acquire();
        match result {
            Ok((index, suboptimal)) => {
                // Fixed panels may remain suboptimal indefinitely. Like RetroArch
                // 909983a vulkan_common.c:8102–8121, wait for an actual size
                // change or OUT_OF_DATE rather than rebuilding every frame.
                self.outdated = suboptimal && self.window.handheld_surface().is_none();
                Ok(Some(index))
            }
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => Ok(None),
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.outdated = true;
                Ok(None)
            }
            Err(vk::Result::ERROR_SURFACE_LOST_KHR) => {
                self.lost_surface()?;
                Ok(None)
            }
            Err(_) => Err("acquiring Vulkan swapchain image"),
        }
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
        if self.missed
            && self.window.drawable_size().is_some()
            && let Some(host) = self.window.handheld_surface()
        {
            host.request_redraw();
        }
        Ok(())
    }

    pub fn present(
        &mut self,
        ctx: &Context,
        frame: Frame,
        size: (u32, u32),
        flip: bool,
        aspect: Option<f32>,
    ) -> Result<(), &'static str> {
        let index = self.shared.index() as usize;
        self.render(
            ctx,
            index,
            frame,
            Some(Fresh {
                extent: vk::Extent2D {
                    width: size.0,
                    height: size.1,
                },
                flip,
                aspect,
            }),
        )?;
        self.retire_next()
    }

    // True only if presentation lost a race with swapchain invalidation.
    fn render(
        &mut self,
        ctx: &Context,
        index: usize,
        mut frame: Frame,
        fresh: Option<Fresh>,
    ) -> Result<bool, &'static str> {
        // Normally already retired by retire_next. Redraw uses its own slot;
        // also cover a retry after queue_present failed before index advance.
        self.slots[index].commands.wait(&self.shared)?;
        let recorded = self.record(ctx, index, &mut frame, fresh);
        let slot = &self.slots[index];
        let image = match recorded {
            Ok(image) => image,
            Err(error) => {
                // Consume any acquisition, valid core commands and signals even
                // on rejection. Recreate before reusing an unpresented image.
                self.outdated = true;
                slot.commands.submit(ctx, &self.shared, frame)?;
                return Err(error);
            }
        };
        self.missed = self.window.handheld_surface().is_some();
        if image.is_none() && fresh.is_none() {
            return Ok(false);
        }
        // Only reacquiring THIS image lets us signal this semaphore again.
        let finished = image.map(|i| self.chain.as_ref().unwrap().targets[i as usize].finished);
        slot.commands
            .submit_signaling(ctx, &self.shared, frame, finished)?;
        self.scene = slot.scene.clone();
        let (Some(image), Some(finished)) = (image, finished) else {
            return Ok(false);
        };
        self.present_image(image, finished)
    }

    fn record(
        &mut self,
        ctx: &Context,
        index: usize,
        frame: &mut Frame,
        fresh: Option<Fresh>,
    ) -> Result<Option<u32>, &'static str> {
        if let Some(fresh) = fresh {
            super::check_dimensions(fresh.extent.width, fresh.extent.height)?;
            frame
                .source
                .ok_or("Vulkan frame without set_image")?
                .validate_native(ctx.family)?;
        }
        let mut image = self.acquire(ctx, index)?;
        if image.is_none() && self.outdated {
            image = self.acquire(ctx, index)?;
        }
        let slot = &mut self.slots[index];
        if image.is_some() {
            frame.waits.push(slot.available);
        } else if fresh.is_none() {
            return Ok(None);
        }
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
            let viewport = slot
                .scene
                .geometry()
                .map_or(extent.into(), |(size, aspect)| {
                    let (x, y, width, height) =
                        self.window
                            .viewport((extent.width, extent.height), size, aspect);
                    vk::Rect2D {
                        offset: vk::Offset2D {
                            x: x as i32,
                            y: y as i32,
                        },
                        extent: vk::Extent2D { width, height },
                    }
                });
            let output = Output {
                overlay: &chain.overlay,
                format: chain.format,
                layout: vk::ImageLayout::PRESENT_SRC_KHR,
                extent,
                viewport,
                framebuffer: chain.targets[image as usize].framebuffer,
            };
            // SAFETY: Wait on this acquisition and keep both the scene
            // and the chain alive at least until this slot's fence.
            unsafe {
                slot.scene.compose(
                    ctx,
                    cmd,
                    index,
                    &mut slot.upload,
                    &self.window.composition(),
                    output,
                )?
            };
        }
        // SAFETY: Recording succeeded with all render passes closed.
        unsafe { self.device.end_command_buffer(cmd) }
            .map_err(|_| "recording Vulkan presentation")?;
        frame.commands.push(cmd);
        Ok(image)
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
        match result {
            Ok(suboptimal) => {
                self.surface = SurfaceState::Live;
                self.missed = false;
                self.window.presented(call);
                self.outdated |= suboptimal && self.window.handheld_surface().is_none();
                Ok(false)
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.outdated = true;
                Ok(true)
            }
            Err(vk::Result::ERROR_SURFACE_LOST_KHR) => {
                self.lost_surface()?;
                Ok(true)
            }
            Err(_) => {
                self.outdated = true;
                Err("presenting Vulkan swapchain image")
            }
        }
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
