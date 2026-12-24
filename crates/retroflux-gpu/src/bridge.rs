//! One external mailbox, independent of the display's rotating texture leases.
//! The core never has to know whether a frame was displayed, skipped or saved.
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;

use ash::{khr, vk};
use wgpu::hal::api::Vulkan;

use super::{Frame, Output};

const MEMORY: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
const SEMAPHORE: vk::ExternalSemaphoreHandleTypeFlags =
    vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;

/// Byte order in the mailbox. Sampling the lease always yields RGBA.
#[derive(Clone, Copy)]
pub enum ChannelOrder {
    Rgba,
    Bgra,
}

pub struct Handles {
    pub memory: OwnedFd,
    pub allocation_size: u64,
    pub memory_type_index: u32,
    pub ready: OwnedFd,
    pub done: OwnedFd,
    pub device_uuid: [u8; 16],
    pub driver_uuid: [u8; 16],
}

pub struct Bridge {
    output: Output,
    device: ash::Device,
    family: u32,
    image: vk::Image,
    memory: vk::DeviceMemory,
    ready: vk::Semaphore,
    done: vk::Semaphore,
    size: vk::Extent3D,
    pool: Vec<Arc<wgpu::Texture>>,
    last: Option<wgpu::SubmissionIndex>,
}

impl Output {
    /// Export a dedicated optimal RGBA8 image at offset zero and a pair of
    /// binary semaphores. The producer acquires from EXTERNAL in GENERAL.
    pub fn export(&self, width: u32, height: u32) -> Result<(Bridge, Handles), String> {
        self.export_tiled(width, height, vk::ImageTiling::OPTIMAL)
    }

    pub fn export_linear(&self, width: u32, height: u32) -> Result<(Bridge, Handles), String> {
        self.export_tiled(width, height, vk::ImageTiling::LINEAR)
    }

    fn export_tiled(
        &self,
        width: u32,
        height: u32,
        tiling: vk::ImageTiling,
    ) -> Result<(Bridge, Handles), String> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width.max(height) > limit {
            return Err("unsupported external frame size".into());
        }
        // SAFETY: We borrow handles only on the Vulkan backend and retain the
        // wgpu device in Bridge through destruction of all raw children.
        let raw =
            unsafe { self.device.as_hal::<Vulkan>() }.ok_or("display backend is not Vulkan")?;
        // SAFETY: Only compare device identity; never submit across devices.
        let queue = unsafe { self.queue.as_hal::<Vulkan>() }.ok_or("not a Vulkan queue")?;
        if queue.raw_device().handle() != raw.raw_device().handle() {
            return Err("queue does not belong to the display device".into());
        }
        drop(queue);
        let extensions = raw.enabled_device_extensions();
        if !extensions.contains(&khr::external_memory_fd::NAME)
            || !extensions.contains(&khr::external_semaphore_fd::NAME)
            || raw.shared_instance().instance_api_version() < vk::API_VERSION_1_1
        {
            return Err("external Vulkan memory or semaphore FDs unavailable".into());
        }
        let mut bridge = Bridge {
            output: self.clone(),
            device: raw.raw_device().clone(),
            family: raw.queue_family_index(),
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            ready: vk::Semaphore::null(),
            done: vk::Semaphore::null(),
            size: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
            pool: Vec::new(),
            last: None,
        };
        let handles = bridge
            .allocate(
                raw.shared_instance().raw_instance(),
                raw.raw_physical_device(),
                tiling,
            )
            .map_err(|e| format!("exporting Vulkan frame: {e}"))?;
        drop(raw);
        let release = bridge.commands(None)?;
        bridge.last = Some(
            self.queue
                .submit([release])
                .ok_or("initial GPU release failed")?,
        );
        bridge.signal_ready()?;
        Ok((bridge, handles))
    }
}

/// Acquire and release the shared image on either Vulkan device. The
/// producer writes, the display reads, and the initial release has no access.
/// Keep both layout fields identical across the ownership transfer, including
/// the GL handoff, where the semaphore calls specify only GENERAL.
pub fn mailbox_barriers(
    image: vk::Image,
    family: u32,
    access: vk::AccessFlags,
) -> [vk::ImageMemoryBarrier<'static>; 2] {
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let base = vk::ImageMemoryBarrier::default()
        .image(image)
        .subresource_range(range)
        .old_layout(vk::ImageLayout::GENERAL)
        .new_layout(vk::ImageLayout::GENERAL);
    [
        base.src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
            .dst_queue_family_index(family)
            .dst_access_mask(access),
        base.src_queue_family_index(family)
            .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
            .src_access_mask(access),
    ]
}

// Initialize locally before the first release, never on the ownership pair.
fn initial_barriers(image: vk::Image, family: u32) -> [vk::ImageMemoryBarrier<'static>; 2] {
    let [_, release] = mailbox_barriers(image, family, vk::AccessFlags::empty());
    let initialize = release
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .old_layout(vk::ImageLayout::UNDEFINED);
    [initialize, release]
}

impl Bridge {
    fn allocate(
        &mut self,
        instance: &ash::Instance,
        gpu: vk::PhysicalDevice,
        tiling: vk::ImageTiling,
    ) -> Result<Handles, vk::Result> {
        let device = &self.device;
        let usage = vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::SAMPLED;
        let format = vk::Format::R8G8B8A8_UNORM;
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(MEMORY);
        let query = vk::PhysicalDeviceImageFormatInfo2::default()
            .ty(vk::ImageType::TYPE_2D)
            .format(format)
            .tiling(tiling)
            .usage(usage)
            .push_next(&mut external);
        let mut props = vk::ExternalImageFormatProperties::default();
        let mut sem = vk::ExternalSemaphoreProperties::default();
        let mut id = vk::PhysicalDeviceIDProperties::default();
        // SAFETY: All queries use the parent instance and the same physical
        // device. pNext chains and output storage live through each call.
        unsafe {
            instance.get_physical_device_properties2(
                gpu,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut id),
            );
            instance.get_physical_device_image_format_properties2(
                gpu,
                &query,
                &mut vk::ImageFormatProperties2::default().push_next(&mut props),
            )?;
            instance.get_physical_device_external_semaphore_properties(
                gpu,
                &vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(SEMAPHORE),
                &mut sem,
            );
        }
        if !props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
            || !sem
                .external_semaphore_features
                .contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
        {
            return Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED);
        }
        let mut ext = vk::ExternalMemoryImageCreateInfo::default().handle_types(MEMORY);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(self.size)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(tiling)
            .usage(usage)
            .push_next(&mut ext);
        let mem_fd = khr::external_memory_fd::Device::new(instance, device);
        let sem_fd = khr::external_semaphore_fd::Device::new(instance, device);
        // SAFETY: Dedicated storage uses the image's own requirements. Every
        // successful creation is recorded immediately for partial cleanup.
        // Vulkan transfers a distinct owned descriptor on each successful get.
        unsafe {
            self.image = device.create_image(&info, None)?;
            let req = device.get_image_memory_requirements(self.image);
            let memory = instance.get_physical_device_memory_properties(gpu);
            let index = (0..memory.memory_type_count)
                .find(|&i| {
                    req.memory_type_bits & (1 << i) != 0
                        && memory.memory_types[i as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or(vk::Result::ERROR_FEATURE_NOT_PRESENT)?;
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(self.image);
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(MEMORY);
            let allocation = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index)
                .push_next(&mut dedicated)
                .push_next(&mut export);
            self.memory = device.allocate_memory(&allocation, None)?;
            device.bind_image_memory(self.image, self.memory, 0)?;
            let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(SEMAPHORE);
            let info = vk::SemaphoreCreateInfo::default().push_next(&mut export);
            self.ready = device.create_semaphore(&info, None)?;
            self.done = device.create_semaphore(&info, None)?;
            let semaphore = |handle| {
                sem_fd
                    .get_semaphore_fd(
                        &vk::SemaphoreGetFdInfoKHR::default()
                            .handle_type(SEMAPHORE)
                            .semaphore(handle),
                    )
                    .map(|fd| OwnedFd::from_raw_fd(fd))
            };
            let memory = mem_fd.get_memory_fd(
                &vk::MemoryGetFdInfoKHR::default()
                    .handle_type(MEMORY)
                    .memory(self.memory),
            )?;
            Ok(Handles {
                memory: OwnedFd::from_raw_fd(memory),
                allocation_size: req.size,
                memory_type_index: index,
                ready: semaphore(self.ready)?,
                done: semaphore(self.done)?,
                device_uuid: id.device_uuid,
                driver_uuid: id.driver_uuid,
            })
        }
    }

    // Stage the signal only AFTER release has been submitted. A concurrent
    // display submit may consume it, but can never signal too early. Conversely
    // a staged wait can run earlier, never later, than the acquire submission.
    // wgpu serializes submissions on this queue, including its relay semaphore.
    fn signal_ready(&mut self) -> Result<(), String> {
        let queue = &self.output.queue;
        // SAFETY: Both semaphores belong to this queue's device and remain
        // live through completion of the final submission below.
        let raw = unsafe { queue.as_hal::<Vulkan>() }.ok_or("missing Vulkan queue")?;
        raw.add_signal_semaphore(self.ready, None);
        drop(raw);
        let Some(index) = queue.submit([]) else {
            // SAFETY: Same queue and pending signal as above.
            if let Some(raw) = unsafe { queue.as_hal::<Vulkan>() } {
                raw.remove_signal_semaphore(self.ready);
            }
            return Err("GPU ready signal failed".into());
        };
        self.last = Some(index);
        Ok(())
    }

    /// Acquire completed external pixels, copy to a leased display texture,
    /// and return the mailbox. No host wait or mapping on the frame path.
    ///
    /// # Safety
    /// The matching producer must have waited `ready`, released the image
    /// to EXTERNAL in GENERAL and submitted a signal of `done` exactly once.
    /// Retire this bridge on error; never reuse an unbalanced semaphore pair.
    pub unsafe fn receive(&mut self, order: ChannelOrder) -> Result<Frame, String> {
        let mut prepare = self
            .output
            .device
            .create_command_encoder(&Default::default());
        // Raw Vulkan copies between size-compatible color formats preserve
        // every byte. Let the sampled texture interpret channel order and
        // match the presenter's transfer function, even for sRGB core views.
        let format = match order {
            ChannelOrder::Rgba => self.output.format,
            ChannelOrder::Bgra if self.output.format.has_srgb_suffix() => {
                wgpu::TextureFormat::Bgra8UnormSrgb
            }
            ChannelOrder::Bgra => wgpu::TextureFormat::Bgra8Unorm,
        };
        let texture = self.texture(&mut prepare, format)?;
        prepare.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: texture.as_ref(),
                selector: None,
                state: wgpu::TextureUses::COPY_DST,
            }),
        );
        let copy = self.commands(Some(&texture))?;
        let commands = [prepare.finish(), copy];
        let queue = &self.output.queue;
        // SAFETY: Caller guarantees the matching signal is submitted.
        let raw = unsafe { queue.as_hal::<Vulkan>() }.ok_or("missing Vulkan queue")?;
        raw.add_wait_semaphore(self.done, None, vk::PipelineStageFlags::ALL_COMMANDS);
        drop(raw);
        let Some(index) = queue.submit(commands) else {
            // SAFETY: Same queue and pending wait as above.
            if let Some(raw) = unsafe { queue.as_hal::<Vulkan>() } {
                raw.remove_wait_semaphore(self.done);
            }
            return Err("GPU copy submission failed".into());
        };
        self.last = Some(index);
        self.signal_ready()?;
        Ok(Frame {
            texture,
            device: self.output.device.clone(),
            queue: self.output.queue.clone(),
            capture: Arc::default(),
        })
    }

    fn texture(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        format: wgpu::TextureFormat,
    ) -> Result<Arc<wgpu::Texture>, String> {
        if let Some(t) = self
            .pool
            .iter()
            .find(|t| Arc::strong_count(t) == 1 && t.format() == format)
        {
            return Ok(t.clone());
        }
        // Latest, queued, consumer and renderer can each pin a distinct image.
        if self.pool.len() >= 5 {
            // A format switch may need to replace a free, incompatible slot.
            let free = self
                .pool
                .iter()
                .position(|t| Arc::strong_count(t) == 1)
                .ok_or("all hardware frame slots held")?;
            self.pool.swap_remove(free);
        }
        let texture = Arc::new(self.output.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Hardware frame"),
            size: wgpu::Extent3d {
                width: self.size.width,
                height: self.size.height,
                depth_or_array_layers: 1,
            },
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            format,
            texture_binding_view_dimension: None,
            view_formats: &[],
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
        }));
        // Initialize once so wgpu's lazy clear can't erase a subsequent raw copy.
        let view = texture.create_view(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Default::default(),
            })],
            ..Default::default()
        });
        self.pool.push(texture.clone());
        Ok(texture)
    }

    fn commands(&self, destination: Option<&wgpu::Texture>) -> Result<wgpu::CommandBuffer, String> {
        let mut encoder = self
            .output
            .device
            .create_command_encoder(&Default::default());
        let [begin, release] = if destination.is_some() {
            mailbox_barriers(self.image, self.family, vk::AccessFlags::TRANSFER_READ)
        } else {
            initial_barriers(self.image, self.family)
        };
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        // SAFETY: Raw encoding has a dedicated encoder. The preceding wgpu
        // command buffer transitions the pooled destination to COPY_DST; the
        // raw copy preserves that layout. Bridge owns both images until idle.
        unsafe {
            let dst = destination
                .map(|t| {
                    t.as_hal::<Vulkan>()
                        .map(|t| t.raw_handle())
                        .ok_or("missing Vulkan texture")
                })
                .transpose()?;
            encoder.as_hal_mut::<Vulkan, _, _>(|raw| -> Result<(), String> {
                let command = raw.ok_or("missing Vulkan command encoder")?.raw_handle();
                self.device.cmd_pipeline_barrier(
                    command,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[begin],
                );
                if let Some(dst) = dst {
                    let copy = vk::ImageCopy::default()
                        .src_subresource(layers)
                        .dst_subresource(layers)
                        .extent(self.size);
                    self.device.cmd_copy_image(
                        command,
                        self.image,
                        begin.new_layout,
                        dst,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[copy],
                    );
                }
                self.device.cmd_pipeline_barrier(
                    command,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[release],
                );
                Ok(())
            })?;
        }
        Ok(encoder.finish())
    }
}

#[test]
fn mailbox_ownership_transfers_preserve_the_external_layout() {
    let [initialize, first_release] = initial_barriers(vk::Image::null(), 3);
    assert_eq!(initialize.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(initialize.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(initialize.old_layout, vk::ImageLayout::UNDEFINED);
    assert_eq!(initialize.new_layout, vk::ImageLayout::GENERAL);
    assert_eq!(first_release.old_layout, vk::ImageLayout::GENERAL);
    assert_eq!(first_release.new_layout, vk::ImageLayout::GENERAL);
    for access in [
        vk::AccessFlags::TRANSFER_READ,
        vk::AccessFlags::TRANSFER_WRITE,
    ] {
        let [acquire, release] = mailbox_barriers(vk::Image::null(), 3, access);
        for barrier in [acquire, release] {
            assert_eq!(barrier.old_layout, vk::ImageLayout::GENERAL);
            assert_eq!(barrier.new_layout, vk::ImageLayout::GENERAL);
        }
        assert_eq!(acquire.src_queue_family_index, vk::QUEUE_FAMILY_EXTERNAL);
        assert_eq!(acquire.dst_queue_family_index, 3);
        assert_eq!(acquire.dst_access_mask, access);
        assert_eq!(release.src_queue_family_index, 3);
        assert_eq!(release.dst_queue_family_index, vk::QUEUE_FAMILY_EXTERNAL);
        assert_eq!(release.src_access_mask, access);
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(index) = self.last.take() {
            let _ = self.output.device.poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: None,
            });
        }
        // SAFETY: No outstanding raw commands. Vulkan accepts null children
        // during partial construction. The wgpu device outlives this cleanup.
        unsafe {
            self.device.destroy_semaphore(self.done, None);
            self.device.destroy_semaphore(self.ready, None);
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}
