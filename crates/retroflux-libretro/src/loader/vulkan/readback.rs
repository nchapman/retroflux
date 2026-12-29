//! One bounded, reusable transfer slot. The source stays core-owned; only
//! the selected mip and array layer are touched, and its layout is preserved.

use ash::{Device, vk};

use super::context::Context;
use super::frame::{Frame, Shared, Source};

enum Destination {
    Host(vk::Buffer),
    #[cfg(all(target_os = "macos", feature = "gpu"))]
    Metal {
        image: vk::Image,
        flip: bool,
    },
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    External {
        image: vk::Image,
        family: u32,
        scratch: Option<vk::Image>,
    },
}

pub(super) struct Readback {
    device: Device,
    pool: vk::CommandPool,
    command: vk::CommandBuffer,
    fence: vk::Fence,
    queue: vk::Queue,
    pending: std::cell::Cell<bool>,
    staging: Option<Staging>,
}

struct Staging {
    device: Device,
    buffer: vk::Buffer,
    size: usize,
    memory: vk::DeviceMemory,
    mapped: *mut u8,
}

// Never clear pending solely because a wait failed. Vulkan's Lost Device
// rules count DEVICE_LOST as completion for resource lifetime, not success.
fn finish_submission(
    wait: Result<(), vk::Result>,
    idle: impl FnOnce() -> Result<(), vk::Result>,
    signaled: impl FnOnce() -> Result<bool, vk::Result>,
) -> Result<(), &'static str> {
    match wait {
        Ok(()) => return Ok(()),
        Err(vk::Result::ERROR_DEVICE_LOST) => return Err(super::context::DEVICE_LOST),
        Err(_) => {}
    }
    match idle() {
        Ok(()) => Err("waiting for Vulkan frame"),
        Err(vk::Result::ERROR_DEVICE_LOST) => Err(super::context::DEVICE_LOST),
        Err(_) => match signaled() {
            Ok(true) => Err("waiting for Vulkan queue"),
            Err(vk::Result::ERROR_DEVICE_LOST) => Err(super::context::DEVICE_LOST),
            // Returning to native code or unwinding through Drop could free
            // live core resources. Neither device loss nor completion is known.
            _ => {
                retroflux_core::log!(
                    "cannot safely retire a Vulkan submission after fence and queue failures"
                );
                std::process::abort();
            }
        },
    }
}

#[cfg(any(test, all(target_os = "linux", feature = "gpu")))]
fn native_submission(
    mut frame: Frame,
    done: Option<vk::Semaphore>,
    reset: impl FnOnce() -> Result<(), vk::Result>,
    mut submit: impl FnMut(&Frame, Option<vk::Semaphore>, bool) -> Result<(), vk::Result>,
    idle: impl FnMut() -> Result<(), vk::Result>,
) -> Result<(), &'static str> {
    let (message, error) = match reset() {
        Err(error) => ("resetting Vulkan fence", error),
        Ok(()) => match submit(&frame, done, true) {
            Ok(()) => return Ok(()),
            Err(error) => ("submitting Vulkan frame", error),
        },
    };
    retroflux_core::log!("{message}: {error}");
    if error != vk::Result::ERROR_DEVICE_LOST {
        // No wait was accepted. Drop the appended presentation command and
        // signal, but consume the WSI acquisition and core work together.
        // Bypass the failed fence; once accepted only the idle wait may retry.
        if done.is_some() {
            frame.commands.pop();
        }
        match submit(&frame, None, false) {
            Ok(()) => {
                let _ = super::context::retire(idle);
            }
            Err(vk::Result::ERROR_DEVICE_LOST) => {}
            Err(error) => {
                // Idle alone cannot retire a WSI signal without a queue wait.
                retroflux_core::log!("Cannot safely retire Vulkan frame: {error}");
                std::process::abort();
            }
        }
    }
    Err(message)
}

impl Drop for Readback {
    fn drop(&mut self) {
        // SAFETY: The GPU target drains its slots before drop; host transfers
        // complete synchronously. The pool owns our command buffer. Null
        // handles are valid during cleanup after partial construction.
        unsafe {
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.pool, None);
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // SAFETY: No pending GPU access or outstanding host references. Only
        // the successfully mapped allocation needs unmapping.
        unsafe {
            if !self.mapped.is_null() {
                self.device.unmap_memory(self.memory);
            }
            self.device.destroy_buffer(self.buffer, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Staging {
    fn new(ctx: &Context, size: usize) -> Result<Self, &'static str> {
        let device = &ctx.device;
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(vk::BufferUsageFlags::TRANSFER_DST);
        // SAFETY: The device and physical device belong to this context. The
        // buffer has a nonzero, bounded size and will only use our one queue.
        unsafe {
            let mut staging = Self {
                device: device.clone(),
                buffer: device
                    .create_buffer(&info, None)
                    .map_err(|_| "creating Vulkan readback buffer")?,
                size,
                memory: vk::DeviceMemory::null(),
                mapped: std::ptr::null_mut(),
            };
            let requirements = device.get_buffer_memory_requirements(staging.buffer);
            let properties = ctx
                .instance()
                .get_physical_device_memory_properties(ctx.gpu);
            let visible =
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let (index, _) = properties.memory_types[..properties.memory_type_count as usize]
                .iter()
                .enumerate()
                .filter(|(i, ty)| {
                    requirements.memory_type_bits & (1 << i) != 0
                        && ty.property_flags.contains(visible)
                })
                .max_by_key(|(_, ty)| {
                    ty.property_flags
                        .contains(vk::MemoryPropertyFlags::HOST_CACHED)
                })
                .ok_or("no coherent Vulkan readback memory")?;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(index as u32);
            staging.memory = device
                .allocate_memory(&alloc, None)
                .map_err(|_| "allocating Vulkan readback memory")?;
            device
                .bind_buffer_memory(staging.buffer, staging.memory, 0)
                .map_err(|_| "binding Vulkan readback memory")?;
            staging.mapped = device
                .map_memory(
                    staging.memory,
                    0,
                    vk::WHOLE_SIZE,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|_| "mapping Vulkan readback memory")?
                .cast();
            Ok(staging)
        }
    }
}

impl Readback {
    pub fn new(ctx: &Context) -> Result<Self, String> {
        let pool = vk::CommandPoolCreateInfo::default().queue_family_index(ctx.family);
        let device = &ctx.device;
        // SAFETY: Only the owner thread records into this dedicated pool for
        // the negotiated family. The guard cleans up on any intermediate error.
        unsafe {
            let mut target = Self {
                device: device.clone(),
                pool: device
                    .create_command_pool(&pool, None)
                    .map_err(|e| format!("creating Vulkan command pool: {e}"))?,
                command: vk::CommandBuffer::null(),
                fence: vk::Fence::null(),
                queue: ctx.queue,
                pending: std::cell::Cell::new(false),
                staging: None,
            };
            let alloc = vk::CommandBufferAllocateInfo::default()
                .command_pool(target.pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            target.command = device
                .allocate_command_buffers(&alloc)
                .map_err(|e| format!("allocating Vulkan command buffer: {e}"))?[0];
            target.fence = device
                .create_fence(&vk::FenceCreateInfo::default(), None)
                .map_err(|e| format!("creating Vulkan fence: {e}"))?;
            Ok(target)
        }
    }

    pub fn read(
        &mut self,
        ctx: &Context,
        shared: &Shared,
        mut frame: Frame,
        width: u32,
        height: u32,
        pixels: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        let size = width as usize * height as usize * 4;
        let transfer = (|| {
            let source = frame.source.ok_or("Vulkan frame without set_image")?;
            let order = source.validate(ctx.family)?;
            if self
                .staging
                .as_ref()
                .is_none_or(|buffer| buffer.size < size)
            {
                self.staging = Some(Staging::new(ctx, size)?);
            }
            let buffer = self.staging.as_ref().unwrap().buffer;
            self.record(source, width, height, Destination::Host(buffer))?;
            frame.commands.push(self.command);
            Ok::<_, &'static str>(order)
        })();
        // Even on an unsupported image, finish valid core work and signal its
        // semaphore. Otherwise a core waiting for reuse can hang in teardown.
        self.submit(ctx, shared, frame)?;
        let order = transfer?;
        let staging = self.staging.as_ref().unwrap();
        pixels.resize(size, 0);
        // SAFETY: The transfer wrote exactly size bytes into coherent mapped
        // memory. The host barrier and fence completed before this read, and
        // the next transfer cannot start until this owner-thread call returns.
        let mapped = unsafe { std::slice::from_raw_parts(staging.mapped, size) };
        order.copy_xrgb(mapped, pixels);
        Ok(())
    }

    pub(super) fn finish_without_pixels(
        &self,
        ctx: &Context,
        shared: &Shared,
        frame: Frame,
    ) -> Result<(), &'static str> {
        // Validate even discarded images, but retire the core's commands and
        // one-shot sync objects before returning any image error.
        let valid = frame
            .source
            .ok_or("Vulkan frame without set_image")
            .and_then(|source| source.validate(ctx.family));
        self.submit(ctx, shared, frame)?;
        valid.map(|_| ())
    }

    pub fn submit(&self, ctx: &Context, shared: &Shared, frame: Frame) -> Result<(), &'static str> {
        self.submit_signaling(ctx, shared, frame, None)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn copy_to_mailbox(
        &self,
        ctx: &Context,
        shared: &Shared,
        target: &super::gpu::Target,
        scratch: Option<vk::Image>,
        consumed: &mut bool,
    ) -> Result<retroflux_gpu::ChannelOrder, &'static str> {
        shared.refresh_checked(
            false,
            |source| {
                let source = source.ok_or("Vulkan frame without set_image")?;
                let order = source.validate(ctx.family)?;
                self.record(
                    source,
                    target.width,
                    target.height,
                    Destination::External {
                        image: target.image,
                        family: ctx.family,
                        scratch,
                    },
                )?;
                *consumed = true;
                Ok(match order {
                    Order::Rgba => retroflux_gpu::ChannelOrder::Rgba,
                    Order::Bgra => retroflux_gpu::ChannelOrder::Bgra,
                })
            },
            |mut frame| {
                frame.commands.push(self.command);
                frame.waits.push(target.ready);
                self.submit_signaling(ctx, shared, frame, Some(target.done))?;
                target.retire_next(shared)
            },
        )
    }

    #[cfg(all(target_os = "macos", feature = "gpu"))]
    pub(super) fn copy_to_metal(
        &self,
        ctx: &Context,
        shared: &Shared,
        size: (u32, u32),
        flip: bool,
        consumed: &mut bool,
        prepare: impl FnOnce(bool) -> Result<vk::Image, &'static str>,
    ) -> Result<(), &'static str> {
        shared.refresh_checked(
            false,
            |source| {
                let source = source.ok_or("Vulkan frame without set_image")?;
                let image = prepare(matches!(source.validate(ctx.family)?, Order::Bgra))?;
                self.record(source, size.0, size.1, Destination::Metal { image, flip })?;
                *consumed = true;
                Ok(())
            },
            |mut frame| {
                frame.commands.push(self.command);
                self.submit(ctx, shared, frame)
            },
        )
    }

    pub(super) fn submit_signaling(
        &self,
        ctx: &Context,
        shared: &Shared,
        frame: Frame,
        done: Option<vk::Semaphore>,
    ) -> Result<(), &'static str> {
        debug_assert!(!self.pending.get());
        // An image alone can follow a direct submission by the core on our
        // queue. Fence that work too; only a work-free duplicate can skip it.
        if frame.source.is_none() && !frame.has_work() && done.is_none() {
            return Ok(());
        }
        // SAFETY: This slot has no pending submission.
        unsafe { self.device.reset_fences(&[self.fence]) }.map_err(|_| "resetting Vulkan fence")?;
        Self::enqueue(ctx, shared, &frame, done, self.fence)
            .map_err(|_| "submitting Vulkan frame")?;
        self.submitted(shared, done)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub(super) fn submit_native(
        &self,
        ctx: &Context,
        shared: &Shared,
        frame: Frame,
        done: Option<vk::Semaphore>,
    ) -> Result<(), &'static str> {
        debug_assert!(!self.pending.get());
        if !frame.has_work() && done.is_none() {
            return Ok(());
        }
        native_submission(
            frame,
            done,
            // SAFETY: This slot has no pending submission.
            || unsafe { self.device.reset_fences(&[self.fence]) },
            |frame, done, fenced| {
                let fence = if fenced {
                    self.fence
                } else {
                    vk::Fence::null()
                };
                Self::enqueue(ctx, shared, frame, done, fence)
            },
            || {
                shared.with_queue(|| {
                    // SAFETY: The queue lock covers the entire retirement wait.
                    unsafe { self.device.queue_wait_idle(self.queue) }
                })
            },
        )?;
        self.submitted(shared, done)
    }

    fn enqueue(
        ctx: &Context,
        shared: &Shared,
        frame: &Frame,
        done: Option<vk::Semaphore>,
        fence: vk::Fence,
    ) -> Result<(), vk::Result> {
        let signals = [frame.signal, done.unwrap_or_default()];
        let signals = match (frame.signal == vk::Semaphore::null(), done.is_some()) {
            (false, true) => &signals[..],
            (false, false) => &signals[..1],
            (true, true) => &signals[1..],
            (true, false) => &[],
        };
        let stages = vec![vk::PipelineStageFlags::ALL_COMMANDS; frame.waits.len()];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(&frame.waits)
            .wait_dst_stage_mask(&stages)
            .command_buffers(&frame.commands)
            .signal_semaphores(signals);
        // SAFETY: Live, submit-ready commands and binary semaphores. Only
        // submit under the core queue lock, with a reset or null fence.
        shared.with_queue(|| unsafe { ctx.device.queue_submit(ctx.queue, &[submit], fence) })
    }

    fn submitted(&self, shared: &Shared, done: Option<vk::Semaphore>) -> Result<(), &'static str> {
        self.pending.set(true);
        // Only external transfers have a matching display-side semaphore
        // wait. CPU reads and core-only submissions still finish here.
        if done.is_none() {
            self.wait(shared)?;
        }
        Ok(())
    }

    pub fn wait(&self, shared: &Shared) -> Result<(), &'static str> {
        if !self.pending.get() {
            return Ok(());
        }
        #[cfg(all(test, target_os = "linux", feature = "gpu"))]
        let start = std::time::Instant::now();
        // SAFETY: This slot owns a submitted fence. The queue belongs to
        // this session and the fallback idle wait takes the core's queue lock.
        let result = unsafe {
            finish_submission(
                self.device.wait_for_fences(&[self.fence], true, u64::MAX),
                || shared.with_queue(|| self.device.queue_wait_idle(self.queue)),
                || self.device.get_fence_status(self.fence),
            )
        };
        self.pending.set(false);
        #[cfg(all(test, target_os = "linux", feature = "gpu"))]
        super::bench::FENCE_WAIT.set(Some(start.elapsed()));
        result
    }

    pub(super) fn begin(&self) -> Result<vk::CommandBuffer, &'static str> {
        debug_assert!(!self.pending.get());
        // SAFETY: The slot is retired before its dedicated pool is reused.
        unsafe {
            self.device
                .reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())
                .map_err(|_| "resetting Vulkan command pool")?;
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.device
                .begin_command_buffer(self.command, &begin)
                .map_err(|_| "beginning Vulkan command buffer")?;
        }
        Ok(self.command)
    }

    fn record(
        &self,
        source: Source,
        width: u32,
        height: u32,
        destination: Destination,
    ) -> Result<(), &'static str> {
        let device = &self.device;
        let command = self.command;
        let range = source.range.level_count(1).layer_count(1);
        // In GENERAL the core may concurrently read this image. Even a
        // temporary change to TRANSFER_SRC_OPTIMAL would violate its contract.
        let layout = if source.layout == vk::ImageLayout::GENERAL {
            source.layout
        } else {
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL
        };
        let image = vk::ImageMemoryBarrier::default()
            .image(source.image)
            .subresource_range(range)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let before = image
            .old_layout(source.layout)
            .new_layout(layout)
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_READ);
        let copy = vk::BufferImageCopy::default()
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .mip_level(range.base_mip_level)
                    .base_array_layer(range.base_array_layer)
                    .layer_count(1),
            )
            .image_extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            });
        let after = image
            .old_layout(layout)
            .new_layout(source.layout)
            .src_access_mask(vk::AccessFlags::TRANSFER_READ)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        let host = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::HOST_READ);
        // SAFETY: The core supplies a single-sampled TRANSFER_SRC image covering
        // the reported dimensions and retains it through sync. We validated the
        // format, family and layout, and allocated enough tightly packed storage.
        unsafe {
            self.begin()?;
            device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[before],
            );
            match destination {
                Destination::Host(buffer) => {
                    device.cmd_copy_image_to_buffer(command, source.image, layout, buffer, &[copy])
                }
                #[cfg(all(target_os = "macos", feature = "gpu"))]
                Destination::Metal { image, flip } => {
                    super::gpu::copy(device, command, (source.image, layout), copy, image, flip);
                }
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                Destination::External {
                    image,
                    family,
                    scratch,
                } => {
                    super::gpu::copy_to_mailbox(
                        device,
                        command,
                        (source.image, layout),
                        copy,
                        image,
                        family,
                        scratch,
                    );
                }
            }
            device.cmd_pipeline_barrier(
                command,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::ALL_COMMANDS | vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                if matches!(destination, Destination::Host(_)) {
                    std::slice::from_ref(&host)
                } else {
                    &[]
                },
                &[],
                &[after],
            );
            device
                .end_command_buffer(command)
                .map_err(|_| "ending Vulkan readback")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Order {
    Rgba,
    Bgra,
}

impl Source {
    pub(super) fn validate_image(self, family: u32) -> Result<(), &'static str> {
        if self.family != vk::QUEUE_FAMILY_IGNORED && self.family != family {
            return Err("Vulkan queue family ownership transfer unsupported");
        }
        if self.image == vk::Image::null()
            || !matches!(
                self.layout,
                vk::ImageLayout::GENERAL | vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
            )
            || self.range.aspect_mask != vk::ImageAspectFlags::COLOR
            || self.range.level_count == 0
            || self.range.layer_count == 0
        {
            return Err("invalid Vulkan image or layout");
        }
        Ok(())
    }

    fn validate(self, family: u32) -> Result<Order, &'static str> {
        self.validate_image(family)?;
        let map = self.components;
        use vk::ComponentSwizzle as Swizzle;
        let swapped = match (map.r, map.g, map.b) {
            (
                Swizzle::IDENTITY | Swizzle::R,
                Swizzle::IDENTITY | Swizzle::G,
                Swizzle::IDENTITY | Swizzle::B,
            ) => false,
            (Swizzle::B, Swizzle::IDENTITY | Swizzle::G, Swizzle::R) => true,
            _ => return Err("unsupported Vulkan image component swizzle"),
        };
        let bgra = match self.format {
            vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => false,
            vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => true,
            #[cfg(target_endian = "little")]
            vk::Format::A8B8G8R8_UNORM_PACK32 | vk::Format::A8B8G8R8_SRGB_PACK32 => false,
            _ => return Err("unsupported Vulkan image format"),
        };
        Ok(if bgra ^ swapped {
            Order::Bgra
        } else {
            Order::Rgba
        })
    }
}

impl Order {
    fn copy_xrgb(self, mapped: &[u8], pixels: &mut [u8]) {
        debug_assert_eq!(mapped.len(), pixels.len());
        debug_assert_eq!(mapped.len() % 4, 0);
        for (&src, dst) in mapped
            .as_chunks::<4>()
            .0
            .iter()
            .zip(pixels.as_chunks_mut::<4>().0)
        {
            // Assemble 0xXXRRGGBB before forcing opaque alpha in native byte order.
            let rgb = match self {
                Self::Rgba => u32::from_be_bytes(src) >> 8,
                Self::Bgra => u32::from_le_bytes(src),
            };
            *dst = (rgb | 0xff00_0000).to_ne_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    mod conversion;
    mod native_failures;

    use super::*;
    use ash::vk::Handle;

    #[test]
    fn failed_wait_still_retires_the_submission() {
        let oom = Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY);
        assert_eq!(
            finish_submission(oom, || oom, || Ok(true)),
            Err("waiting for Vulkan queue")
        );
        assert_eq!(
            finish_submission(oom, || Ok(()), || unreachable!()),
            Err("waiting for Vulkan frame")
        );
        assert_eq!(
            finish_submission(
                Err(vk::Result::ERROR_DEVICE_LOST),
                || unreachable!(),
                || unreachable!()
            ),
            Err("Vulkan device lost")
        );
    }

    #[test]
    fn readback_validates_source_and_produces_native_xrgb() {
        let converted = |source: Source| {
            let mut pixel = [0; 4];
            source
                .validate(1)
                .unwrap()
                .copy_xrgb(&[1, 2, 3, 4], &mut pixel);
            pixel
        };
        let mut source = Source {
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            view: vk::ImageView::from_raw(2),
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            view_type: vk::ImageViewType::TYPE_2D,
            image: vk::Image::from_raw(1),
            layout: vk::ImageLayout::GENERAL,
            format: vk::Format::R8G8B8A8_SRGB,
            components: vk::ComponentMapping::default(),
            range: vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1),
            family: vk::QUEUE_FAMILY_IGNORED,
        };
        assert_eq!(converted(source), 0xff010203_u32.to_ne_bytes());
        source.format = vk::Format::B8G8R8A8_UNORM;
        source.layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        source.family = 1;
        assert_eq!(converted(source), 0xff030201_u32.to_ne_bytes());
        source.components.r = vk::ComponentSwizzle::B;
        assert!(source.validate(1).is_err(), "replicated blue isn't a swap");
        source.components.b = vk::ComponentSwizzle::R;
        assert_eq!(converted(source), 0xff010203_u32.to_ne_bytes());
        assert!(source.validate(2).is_err());
        source.layout = vk::ImageLayout::UNDEFINED;
        assert!(source.validate(1).is_err());
        source.layout = vk::ImageLayout::GENERAL;
        source.format = vk::Format::R16G16B16A16_SFLOAT;
        assert!(source.validate(1).is_err());
    }
}
