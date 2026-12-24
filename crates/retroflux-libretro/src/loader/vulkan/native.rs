//! Direct presentation on the negotiated core device. As in RetroArch 1.22.2
//! (69a4f0e, gfx/drivers/vulkan.c), append our draw to the core's submission.
//! Virtual sync slots rotate independently of the compositor's buffer order.

use std::sync::Arc;

use ash::{Device, Entry, vk};

use super::super::NativeWindow;
use super::context::Context;
use super::frame::{Frame, SLOTS, Shared, Source};
use super::readback::Readback;
use swapchain::Swapchain;

mod pipeline;
mod swapchain;

struct Slot {
    commands: Readback,
    available: vk::Semaphore,
}

pub(super) struct Presenter {
    entry: &'static Entry,
    device: Device,
    queue: vk::Queue,
    shared: Arc<Shared>,
    window: NativeWindow,
    slots: Vec<Slot>,
    chain: Option<Swapchain>,
    outdated: bool,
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
            chain: Some(Swapchain::new(entry, ctx, window.size())?),
            window,
            slots: Vec::with_capacity(SLOTS as usize),
            outdated: false,
        };
        for _ in 0..SLOTS {
            let commands = Readback::new(ctx)?;
            // SAFETY: Fresh binary semaphore for this virtual slot only.
            let available = unsafe {
                ctx.device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            }
            .map_err(|e| format!("creating Wayland acquire semaphore: {e}"))?;
            output.slots.push(Slot {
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
        match self.shared.with_queue(|| {
            // SAFETY: The single negotiated queue is externally synchronized.
            unsafe { self.device.queue_wait_idle(self.queue) }
        }) {
            Ok(()) => result,
            Err(vk::Result::ERROR_DEVICE_LOST) => Err("Vulkan device lost"),
            Err(_) => {
                eprintln!("cannot safely retire Vulkan presentations after queue failure");
                std::process::abort();
            }
        }
    }

    pub fn retire_next(&self) -> Result<(), &'static str> {
        self.slots[self.shared.next_index() as usize]
            .commands
            .wait(&self.shared)
    }

    fn acquire(&mut self, ctx: &Context, slot: usize) -> Result<Option<u32>, &'static str> {
        let size = self.window.size();
        if self.outdated || self.chain.as_ref().is_none_or(|chain| chain.size != size) {
            self.drain()?;
            self.chain = None;
            self.chain = Some(Swapchain::new(self.entry, ctx, size).map_err(|e| {
                eprintln!("Hardware video: {e}");
                "recreating Vulkan swapchain"
            })?);
            self.outdated = false;
        }
        let chain = self.chain.as_ref().unwrap();
        // SAFETY: The slot's submit fence has retired its previous acquire wait.
        // Bound the wait so an occluded FIFO cannot prevent shutdown or audio.
        match unsafe {
            chain.loader.acquire_next_image(
                chain.handle,
                4_000_000,
                self.slots[slot].available,
                vk::Fence::null(),
            )
        } {
            Ok((index, suboptimal)) => {
                self.outdated = suboptimal;
                Ok(Some(index))
            }
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => Ok(None),
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.outdated = true;
                Ok(None)
            }
            Err(_) => Err("acquiring Vulkan swapchain image"),
        }
    }

    pub fn present(
        &mut self,
        ctx: &Context,
        mut frame: Frame,
        size: (u32, u32),
        flip: bool,
        aspect: Option<f32>,
    ) -> Result<(), &'static str> {
        let index = self.shared.index() as usize;
        let acquired = (|| {
            super::check_dimensions(size.0, size.1)?;
            let source = frame.source.ok_or("Vulkan frame without set_image")?;
            source.validate_native(ctx.family)?;
            Ok(self.acquire(ctx, index)?.map(|image| (source, image)))
        })();
        let slot = &self.slots[index];
        let Ok(Some((source, image))) = acquired else {
            // No usable surface/image: still consume valid core work and signal
            // reuse. Otherwise a hidden window or rejected view can hang a core.
            slot.commands.submit(ctx, &self.shared, frame)?;
            self.retire_next()?;
            return acquired.map(|_| ());
        };
        frame.waits.push(slot.available);
        let command = match self.record(index, image, source, size, flip, aspect) {
            Ok(command) => command,
            Err(error) => {
                slot.commands.submit(ctx, &self.shared, frame)?;
                return Err(error);
            }
        };
        frame.commands.push(command);
        let chain = self.chain.as_ref().unwrap();
        // Only reacquiring THIS image lets us signal this semaphore again.
        let finished = chain.targets[image as usize].finished;
        slot.commands
            .submit_signaling(ctx, &self.shared, frame, Some(finished))?;
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(std::slice::from_ref(&finished))
            .swapchains(std::slice::from_ref(&chain.handle))
            .image_indices(std::slice::from_ref(&image));
        let (call, result) = self.shared.with_queue(|| {
            let call = std::time::Instant::now();
            // SAFETY: The negotiated queue supports this surface. The draw transitions
            // the acquired image to PRESENT_SRC_KHR before signaling finished.
            (call, unsafe {
                chain.loader.queue_present(ctx.queue, &info)
            })
        });
        match result {
            Ok(suboptimal) => {
                self.window.presented(call);
                self.outdated |= suboptimal;
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => self.outdated = true,
            Err(_) => return Err("presenting Vulkan swapchain image"),
        }
        self.retire_next()
    }

    fn record(
        &self,
        index: usize,
        image: u32,
        source: Source,
        (width, height): (u32, u32),
        flip: bool,
        aspect: Option<f32>,
    ) -> Result<vk::CommandBuffer, &'static str> {
        let chain = self.chain.as_ref().unwrap();
        let command = self.slots[index].commands.begin()?;
        let extent = chain.extent;
        let (x, y, w, h) =
            self.window
                .viewport((extent.width, extent.height), (width, height), aspect);
        let area = vk::Rect2D::default()
            .offset(vk::Offset2D {
                x: x as i32,
                y: y as i32,
            })
            .extent(vk::Extent2D {
                width: w,
                height: h,
            });
        // SAFETY: The core supplies a sampled, single-sample view covering
        // the active rectangle until slot retirement. libretro_vulkan.h
        // requires a barrier to fragment reads in the core commands or a
        // semaphore wait, both ordered before this draw. No layout change
        // (including GENERAL) or second global memory barrier is needed.
        // The framebuffer and descriptor slot are exclusive.
        unsafe {
            chain.pipeline.draw(
                command,
                index,
                chain.targets[image as usize].framebuffer,
                extent,
                area,
                &source,
                width,
                height,
                flip,
            );
            self.device
                .end_command_buffer(command)
                .map_err(|_| "recording Vulkan presentation")?;
        }
        Ok(command)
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
