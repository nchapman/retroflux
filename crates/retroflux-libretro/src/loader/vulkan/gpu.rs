//! Import the display's dedicated Vulkan mailbox on the core's logical device.
use std::os::fd::{AsRawFd, IntoRawFd};

use ash::{Device, khr, vk};
use retroflux_gpu::{Bridge, Frame, Handles, Output};

use super::{Context, Session, check_dimensions};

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

    pub fn check_read(&self) -> Result<(), &'static str> {
        self.check()?;
        // A sink may reject even a successfully delivered GPU frame. Its core
        // semaphore has already been signaled, so the source may be in reuse.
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
            None => Box::new(Target::new(ctx, &output, width, height)?),
        };
        session.readback.borrow().blit(
            ctx,
            &session.shared,
            &target,
            flip_y,
            &mut self.consumed,
        )?;
        // SAFETY: The fenced submission waited ready, released in GENERAL and
        // signaled done. No subsequent transfer can start during this call.
        let frame = unsafe { target.bridge.receive() }?;
        self.consumed = false;
        self.target = Some(target);
        self.output = Some(output);
        Ok(Some(frame))
    }
}

pub(super) struct Target {
    device: Device,
    bridge: Bridge,
    memory: vk::DeviceMemory,
    pub image: vk::Image,
    pub ready: vk::Semaphore,
    pub done: vk::Semaphore,
    pub width: u32,
    pub height: u32,
}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: Our submission waits its fence before returning. The bridge
        // owns separate handles for the display queue. Nulls cover partial import.
        unsafe {
            self.device.destroy_semaphore(self.ready, None);
            self.device.destroy_semaphore(self.done, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Target {
    fn new(ctx: &Context, output: &Output, width: u32, height: u32) -> Result<Self, String> {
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
            if !instance
                .get_physical_device_format_properties(ctx.gpu, FORMAT)
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::BLIT_DST)
            {
                return Err("Vulkan device cannot blit to RGBA8".into());
            }
        }
        let (bridge, handles) = output.export(width, height)?;
        if handles.device_uuid != id.device_uuid || handles.driver_uuid != id.driver_uuid {
            return Err("Vulkan core and display use different GPUs or drivers".into());
        }
        let mut target = Self {
            device: ctx.device.clone(),
            bridge,
            width,
            height,
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            ready: vk::Semaphore::null(),
            done: vk::Semaphore::null(),
        };
        target
            .import(ctx, handles)
            .map_err(|e| format!("importing Vulkan frame: {e}"))?;
        Ok(target)
    }

    fn import(&mut self, ctx: &Context, handles: Handles) -> Result<(), vk::Result> {
        let instance = ctx.instance();
        let device = &self.device;
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(MEMORY);
        let info = vk::ImageCreateInfo::default()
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

pub(super) unsafe fn blit(
    device: &Device,
    command: vk::CommandBuffer,
    source: (vk::Image, vk::ImageLayout),
    copy: vk::BufferImageCopy,
    image: vk::Image,
    family: u32,
    flip_y: bool,
) {
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let barrier = vk::ImageMemoryBarrier::default()
        .image(image)
        .subresource_range(range);
    let layout = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
    let acquire = barrier
        .src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
        .dst_queue_family_index(family)
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(layout)
        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
    let release = barrier
        .src_queue_family_index(family)
        .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
        .old_layout(layout)
        .new_layout(vk::ImageLayout::GENERAL)
        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE);
    let region = blit_region(copy, flip_y);
    // SAFETY: The caller records the source transitions and submits with the
    // matching ready wait and done signal. Both images cover this exact region.
    unsafe {
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[acquire],
        );
        device.cmd_blit_image(
            command,
            source.0,
            source.1,
            image,
            layout,
            &[region],
            vk::Filter::NEAREST,
        );
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[release],
        );
    }
}

fn blit_region(copy: vk::BufferImageCopy, flip_y: bool) -> vk::ImageBlit {
    let mut offsets = [
        vk::Offset3D::default(),
        vk::Offset3D {
            x: copy.image_extent.width as i32,
            y: copy.image_extent.height as i32,
            z: 1,
        },
    ];
    let region = vk::ImageBlit::default()
        .src_subresource(copy.image_subresource)
        .src_offsets(offsets)
        .dst_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        );
    if flip_y {
        offsets[0].y = offsets[1].y;
        offsets[1].y = 0;
    }
    region.dst_offsets(offsets)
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
    fn flip_only_reverses_destination_rows() {
        let copy = vk::BufferImageCopy::default()
            .image_extent(vk::Extent3D {
                width: 7,
                height: 3,
                depth: 1,
            })
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .mip_level(2)
                    .base_array_layer(4),
            );
        let plain = blit_region(copy, false);
        let flipped = blit_region(copy, true);
        assert_eq!(plain.src_offsets, plain.dst_offsets);
        assert_eq!(plain.src_offsets, flipped.src_offsets);
        assert_eq!(flipped.src_subresource.mip_level, 2);
        assert_eq!(flipped.src_subresource.base_array_layer, 4);
        assert_eq!(flipped.dst_subresource.base_array_layer, 0);
        assert_eq!(
            flipped.dst_offsets.map(|p| (p.x, p.y, p.z)),
            [(0, 3, 0), (7, 0, 1)]
        );
    }
}
