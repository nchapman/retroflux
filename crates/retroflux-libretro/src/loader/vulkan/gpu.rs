//! Import the display's dedicated Vulkan mailbox on the core's logical device.
use std::os::fd::{AsRawFd, IntoRawFd};
use std::sync::Arc;

use ash::{Device, khr, vk};
use retroflux_gpu::{Bridge, Frame, Handles, Output};

use super::frame::{SLOTS, Shared};
use super::{Context, Readback, Session, check_dimensions};

const MEMORY: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
const SEMAPHORE: vk::ExternalSemaphoreHandleTypeFlags =
    vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

#[derive(Default)]
pub(super) struct State {
    output: Option<Output>,
    target: Option<Box<Target>>,
    consumed: bool,
}

impl State {
    pub fn check(&self) -> Result<(), &'static str> {
        if self.consumed {
            return Err("Vulkan GPU output failed after consuming the core frame");
        }
        Ok(())
    }

    pub fn drain(&self) -> Result<(), &'static str> {
        if let Some(target) = &self.target {
            target.drain()?;
        }
        Ok(())
    }

    pub fn retire_next(&self, shared: &Shared) -> Result<(), &'static str> {
        if let Some(target) = &self.target {
            target.retire_next(shared)?;
        }
        Ok(())
    }

    pub fn check_read(&self) -> Result<(), &'static str> {
        self.check()?;
        // A sink may reject even a successfully delivered GPU frame. Its core
        // semaphore signal is already queued, so the source may be in reuse.
        if self.target.is_some() {
            return Err("Vulkan frame already transferred to GPU");
        }
        Ok(())
    }

    pub fn connect(&mut self, output: Output) -> Result<(), String> {
        self.check()?;
        if self.output.is_some() {
            return Err("display already connected".into());
        }
        self.output = Some(output);
        Ok(())
    }

    pub fn render(
        &mut self,
        session: Option<&Session>,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<Option<Frame>, String> {
        self.check()?;
        if self.output.is_none() {
            return Ok(None);
        }
        check_dimensions(width, height)?;
        let session = session.ok_or("Vulkan frame before reset")?;
        // Once transfer starts, retire the bridge on error. Reconnect only
        // when receive has successfully queued the next ready signal.
        let output = self.output.take().expect("display connection checked");
        let target = self
            .target
            .take()
            .filter(|t| (t.width, t.height) == (width, height));
        let ctx = &session.context;
        let mut target = match target {
            Some(target) => target,
            None => Box::new(Target::new(session, &output, width, height)?),
        };
        let scratch = if flip_y && height > 1 {
            Some(
                target
                    .flip_image(ctx)
                    .map_err(|e| format!("allocating Vulkan flip image: {e}"))?,
            )
        } else {
            None
        };
        let slot = &target.slots[session.shared.index() as usize];
        let order =
            slot.copy_to_mailbox(ctx, &session.shared, &target, scratch, &mut self.consumed)?;
        // SAFETY: Producer submission queues the ready wait, GENERAL release
        // and done signal. The display queue waits on done before acquiring.
        let frame = unsafe { target.bridge.receive(order) }?;
        self.consumed = false;
        self.target = Some(target);
        self.output = Some(output);
        Ok(Some(frame))
    }
}

pub(super) struct Target {
    device: Device,
    bridge: Bridge,
    slots: Vec<Readback>,
    shared: Arc<Shared>,
    memory: vk::DeviceMemory,
    scratch: vk::Image,
    scratch_memory: vk::DeviceMemory,
    pub image: vk::Image,
    pub ready: vk::Semaphore,
    pub done: vk::Semaphore,
    pub width: u32,
    pub height: u32,
}

impl Drop for Target {
    fn drop(&mut self) {
        // Resizes, failed receives and disconnects can all retire a target.
        // Even an error retires every slot before returning.
        let _ = self.drain();
        // SAFETY: Producer work is complete. The bridge
        // owns separate handles for the display queue. Nulls cover partial import.
        unsafe {
            self.device.destroy_semaphore(self.ready, None);
            self.device.destroy_semaphore(self.done, None);
            self.device.destroy_image(self.scratch, None);
            self.device.free_memory(self.scratch_memory, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Target {
    pub fn retire_next(&self, shared: &Shared) -> Result<(), &'static str> {
        self.slots[shared.next_index() as usize].wait(shared)
    }

    fn drain(&self) -> Result<(), &'static str> {
        let mut result = Ok(());
        for slot in &self.slots {
            result = result.and(slot.wait(&self.shared));
        }
        result
    }

    fn new(session: &Session, output: &Output, width: u32, height: u32) -> Result<Self, String> {
        let ctx = &session.context;
        let instance = ctx.instance();
        let mut id = vk::PhysicalDeviceIDProperties::default();
        // SAFETY: Use the negotiated device's own dispatch table. A v1 core
        // may have created it without enabling either FD extension.
        unsafe {
            if instance.get_physical_device_properties(ctx.gpu).api_version < vk::API_VERSION_1_1
                || [c"vkGetMemoryFdKHR", c"vkImportSemaphoreFdKHR"]
                    .iter()
                    .any(|name| {
                        instance
                            .get_device_proc_addr(ctx.device.handle(), name.as_ptr())
                            .is_none()
                    })
            {
                return Err("Vulkan device lacks external memory or semaphore FDs".into());
            }
            instance.get_physical_device_properties2(
                ctx.gpu,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut id),
            );
        }
        let (bridge, handles) = output.export(width, height)?;
        if handles.device_uuid != id.device_uuid || handles.driver_uuid != id.driver_uuid {
            return Err("Vulkan core and display use different GPUs or drivers".into());
        }
        let mut target = Self {
            device: ctx.device.clone(),
            bridge,
            shared: session.shared.clone(),
            slots: (0..SLOTS)
                .map(|_| Readback::new(ctx))
                .collect::<Result<_, _>>()?,
            width,
            height,
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            scratch: vk::Image::null(),
            scratch_memory: vk::DeviceMemory::null(),
            ready: vk::Semaphore::null(),
            done: vk::Semaphore::null(),
        };
        target
            .import(ctx, handles)
            .map_err(|e| format!("importing Vulkan frame: {e}"))?;
        Ok(target)
    }

    // Only bottom-up sources need an intermediate. Each submission waits
    // for the display to return this mailbox before it can touch scratch.
    fn flip_image(&mut self, ctx: &Context) -> Result<vk::Image, vk::Result> {
        if self.scratch != vk::Image::null() {
            return Ok(self.scratch);
        }
        let info = self
            .image_info()
            .usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST);
        let device = &self.device;
        // SAFETY: Both handles belong to Target immediately, including on
        // partial failure (which retires the target before any submission).
        unsafe {
            self.scratch = device.create_image(&info, None)?;
            let req = device.get_image_memory_requirements(self.scratch);
            let memory = ctx
                .instance()
                .get_physical_device_memory_properties(ctx.gpu);
            let index = (0..memory.memory_type_count)
                .find(|&i| {
                    req.memory_type_bits & (1 << i) != 0
                        && memory.memory_types[i as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or(vk::Result::ERROR_FEATURE_NOT_PRESENT)?;
            let allocation = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index);
            self.scratch_memory = device.allocate_memory(&allocation, None)?;
            device.bind_image_memory(self.scratch, self.scratch_memory, 0)?;
        }
        Ok(self.scratch)
    }

    fn image_info(&self) -> vk::ImageCreateInfo<'static> {
        vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(FORMAT)
            .extent(vk::Extent3D {
                width: self.width,
                height: self.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
    }

    fn import(&mut self, ctx: &Context, handles: Handles) -> Result<(), vk::Result> {
        let instance = ctx.instance();
        let device = &self.device;
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(MEMORY);
        let info = self
            .image_info()
            .usage(
                vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::COLOR_ATTACHMENT
                    | vk::ImageUsageFlags::SAMPLED,
            )
            .push_next(&mut external);
        let mut external_format =
            vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(MEMORY);
        let query = vk::PhysicalDeviceImageFormatInfo2::default()
            .ty(info.image_type)
            .format(info.format)
            .usage(info.usage)
            .tiling(info.tiling)
            .push_next(&mut external_format);
        let mut memory = vk::ExternalImageFormatProperties::default();
        let mut semaphore = vk::ExternalSemaphoreProperties::default();
        // SAFETY: Query the actual importer; export support alone isn't enough.
        unsafe {
            instance.get_physical_device_image_format_properties2(
                ctx.gpu,
                &query,
                &mut vk::ImageFormatProperties2::default().push_next(&mut memory),
            )?;
            instance.get_physical_device_external_semaphore_properties(
                ctx.gpu,
                &vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(SEMAPHORE),
                &mut semaphore,
            );
        }
        if !memory
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
            || !semaphore
                .external_semaphore_features
                .contains(vk::ExternalSemaphoreFeatureFlags::IMPORTABLE)
        {
            return Err(vk::Result::ERROR_FEATURE_NOT_PRESENT);
        }
        let semaphores = khr::external_semaphore_fd::Device::new(instance, device);
        // SAFETY: Match the export's image and dedicated allocation exactly.
        // Each successful opaque-FD import transfers ownership to Vulkan; on
        // failure OwnedFd still closes that descriptor and all unused ones.
        unsafe {
            self.image = device.create_image(&info, None)?;
            let req = device.get_image_memory_requirements(self.image);
            if handles.allocation_size != req.size
                || handles.memory_type_index >= 32
                || req.memory_type_bits & (1 << handles.memory_type_index) == 0
            {
                return Err(vk::Result::ERROR_INVALID_EXTERNAL_HANDLE);
            }
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(self.image);
            let mut fd = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(MEMORY)
                .fd(handles.memory.as_raw_fd());
            let allocation = vk::MemoryAllocateInfo::default()
                .allocation_size(handles.allocation_size)
                .memory_type_index(handles.memory_type_index)
                .push_next(&mut dedicated)
                .push_next(&mut fd);
            self.memory = device.allocate_memory(&allocation, None)?;
            let _ = handles.memory.into_raw_fd();
            device.bind_image_memory(self.image, self.memory, 0)?;
            for (slot, fd) in [
                (&mut self.ready, handles.ready),
                (&mut self.done, handles.done),
            ] {
                *slot = device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
                let import = vk::ImportSemaphoreFdInfoKHR::default()
                    .semaphore(*slot)
                    .handle_type(SEMAPHORE)
                    .fd(fd.as_raw_fd());
                semaphores.import_semaphore_fd(&import)?;
                let _ = fd.into_raw_fd();
            }
        }
        Ok(())
    }
}

pub(super) unsafe fn copy_to_mailbox(
    device: &Device,
    command: vk::CommandBuffer,
    source: (vk::Image, vk::ImageLayout),
    copy: vk::BufferImageCopy,
    image: vk::Image,
    family: u32,
    scratch: Option<vk::Image>,
) {
    let [acquire, release] =
        retroflux_gpu::mailbox_barriers(image, family, vk::AccessFlags::TRANSFER_WRITE);
    // SAFETY: The caller records the source transitions and submits with the
    // matching ready wait and done signal. All images cover this exact region.
    unsafe {
        let transfer = vk::PipelineStageFlags::TRANSFER;
        // Slots share one mailbox and scratch image. Order consecutive
        // producer accesses explicitly on this queue as well as waiting for
        // the external display (whose submissions are on another device).
        let reuse = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::TRANSFER_READ | vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
        let acquire_images = |images: &[vk::ImageMemoryBarrier<'_>]| {
            device.cmd_pipeline_barrier(
                command,
                transfer,
                transfer,
                vk::DependencyFlags::empty(),
                &[reuse],
                &[],
                images,
            );
        };
        let barrier = |from, to, images: &[vk::ImageMemoryBarrier<'_>]| {
            device.cmd_pipeline_barrier(
                command,
                from,
                to,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                images,
            );
        };
        // The creation format of the core image may differ from its view.
        // Never blit from it: copy the encoded 32-bit texels verbatim first.
        let region = copy_region(copy);
        let copy_to = |target, layout| {
            device.cmd_copy_image(command, source.0, source.1, target, layout, &[region]);
        };
        if let Some(scratch) = scratch {
            let dst = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
            let src = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
            let prepare = vk::ImageMemoryBarrier::default()
                .image(scratch)
                .subresource_range(acquire.subresource_range)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(dst)
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
            acquire_images(&[acquire, prepare]);
            copy_to(scratch, dst);
            let readable = prepare
                .old_layout(dst)
                .new_layout(src)
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ);
            barrier(transfer, transfer, &[readable]);
            // Both images are optimal RGBA8_UNORM. A 1:1 nearest blit
            // reverses Y without sRGB conversion or channel reinterpretation.
            device.cmd_blit_image(
                command,
                scratch,
                src,
                image,
                acquire.new_layout,
                &[flip_region(region)],
                vk::Filter::NEAREST,
            );
        } else {
            acquire_images(&[acquire]);
            copy_to(image, acquire.new_layout);
        }
        barrier(transfer, vk::PipelineStageFlags::BOTTOM_OF_PIPE, &[release]);
    }
}

fn copy_region(copy: vk::BufferImageCopy) -> vk::ImageCopy {
    vk::ImageCopy::default()
        .src_subresource(copy.image_subresource)
        .dst_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        )
        .extent(copy.image_extent)
}

fn flip_region(copy: vk::ImageCopy) -> vk::ImageBlit {
    let end = vk::Offset3D {
        x: copy.extent.width as i32,
        y: copy.extent.height as i32,
        z: 1,
    };
    vk::ImageBlit::default()
        .src_subresource(copy.dst_subresource)
        .dst_subresource(copy.dst_subresource)
        .src_offsets([vk::Offset3D::default(), end])
        .dst_offsets([vk::Offset3D::default().y(end.y), end.y(0)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_is_optional_but_a_consumed_frame_cannot_be_retried() {
        let mut state = State::default();
        assert!(state.render(None, 1, 1, false).unwrap().is_none());
        assert!(state.check_read().is_ok());
        state.consumed = true;
        assert!(state.render(None, 1, 1, false).is_err());
        assert!(state.check_read().is_err());
    }

    #[test]
    fn flip_copies_the_source_in_one_region() {
        let copy = vk::BufferImageCopy::default()
            .image_extent(vk::Extent3D {
                width: 7,
                height: 131,
                depth: 1,
            })
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .mip_level(2)
                    .base_array_layer(4),
            );
        let region = copy_region(copy);
        assert_eq!(region.extent, copy.image_extent);
        assert_eq!(region.src_subresource.mip_level, 2);
        assert_eq!(region.src_subresource.base_array_layer, 4);
        assert_eq!(region.dst_subresource.base_array_layer, 0);
        let flip = flip_region(region);
        assert_eq!(flip.src_subresource.mip_level, 0);
        assert_eq!(flip.src_subresource.base_array_layer, 0);
        assert_eq!(
            flip.src_offsets.map(|p| (p.x, p.y, p.z)),
            [(0, 0, 0), (7, 131, 1)]
        );
        assert_eq!(
            flip.dst_offsets.map(|p| (p.x, p.y, p.z)),
            [(0, 131, 0), (7, 0, 1)]
        );
    }
}
