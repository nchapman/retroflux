//! MoltenVK export. The core's image need not be exportable: copy the selected
//! subresource into our own VkImage and restore the core's layout as for host
//! transfer. A Vulkan fence and the Metal copy completion bracket mailbox use.
use ash::{Device, vk};
use retroflux_gpu::{Frame, MetalSource, Output};

use super::{Context, Session, check_dimensions};

#[derive(Default)]
pub(super) struct State {
    output: Option<Output>,
    mailbox: Option<Mailbox>,
    consumed: bool,
}

impl State {
    pub fn check(&self) -> Result<(), &'static str> {
        if self.consumed {
            Err("Metal transfer failed after consuming the core frame")
        } else {
            Ok(())
        }
    }

    pub fn check_read(&self) -> Result<(), &'static str> {
        self.check()?;
        if self.mailbox.is_some() {
            return Err("Vulkan frame already transferred to Metal");
        }
        Ok(())
    }

    pub fn connect(&mut self, output: Output) -> Result<(), String> {
        self.check()?;
        if self.output.is_some() {
            return Err("display already connected".into());
        }
        output.metal_device().ok_or("display is not using Metal")?;
        self.output = Some(output);
        Ok(())
    }

    pub fn render(
        &mut self,
        session: Option<&Session>,
        width: u32,
        height: u32,
        flip: bool,
    ) -> Result<Option<Frame>, String> {
        self.check()?;
        if self.output.is_none() {
            return Ok(None);
        }
        check_dimensions(width, height)?;
        let session = session.ok_or("Vulkan frame before reset")?;
        let ctx = &session.context;
        let transfer = session.readback.borrow();
        let size = (width, height);
        // Disconnect on setup failure, leaving the pending core submission
        // untouched for fallback. After submission no retry is safe.
        let output = self.output.take().unwrap();
        let mut mailbox = self.mailbox.take().filter(|m| m.size == size);
        transfer.copy_to_metal(
            ctx,
            &session.shared,
            size,
            flip,
            &mut self.consumed,
            |bgra| {
                if mailbox.as_ref().is_none_or(|m| m.bgra != bgra) {
                    mailbox = Some(Mailbox::new(ctx, &output, size, bgra)?);
                }
                let mailbox = mailbox.as_mut().unwrap();
                if let Some(source) = &mut mailbox.source {
                    source.prepare()?;
                }
                Ok(mailbox.image)
            },
        )?;
        let mut mailbox = mailbox.unwrap();
        let frame = mailbox.receive(&output)?;
        self.mailbox = Some(mailbox);
        self.output = Some(output);
        self.consumed = false;
        Ok(Some(frame))
    }
}

struct Mailbox {
    device: Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
    texture: vk::MTLTexture_id,
    size: (u32, u32),
    bgra: bool,
    source: Option<MetalSource>,
}

impl Mailbox {
    fn new(
        ctx: &Context,
        output: &Output,
        size: (u32, u32),
        bgra: bool,
    ) -> Result<Self, &'static str> {
        let device = &ctx.device;
        // A negotiated device may not have enabled the optional extension.
        // SAFETY: Query only the adopted live device, not a global loader stub.
        unsafe {
            ctx.instance()
                .get_device_proc_addr(device.handle(), c"vkExportMetalObjectsEXT".as_ptr())
        }
        .ok_or("VK_EXT_metal_objects unavailable")?;
        let mut export = vk::ExportMetalObjectCreateInfoEXT::default()
            .export_object_type(vk::ExportMetalObjectTypeFlagsEXT::METAL_TEXTURE);
        let info = vk::ImageCreateInfo::default()
            .push_next(&mut export)
            .image_type(vk::ImageType::TYPE_2D)
            .format(if bgra {
                vk::Format::B8G8R8A8_UNORM
            } else {
                vk::Format::R8G8B8A8_UNORM
            })
            .extent(vk::Extent3D {
                width: size.0,
                height: size.1,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC);
        // SAFETY: One owned single-plane image with a dedicated allocation.
        // VK_EXT_metal_objects returns a borrowed texture, live until destruction.
        unsafe {
            let mut mailbox = Self {
                device: device.clone(),
                size,
                bgra,
                source: None,
                image: device
                    .create_image(&info, None)
                    .map_err(|_| "creating Metal mailbox")?,
                memory: vk::DeviceMemory::null(),
                texture: std::ptr::null_mut(),
            };
            let req = device.get_image_memory_requirements(mailbox.image);
            let props = ctx
                .instance()
                .get_physical_device_memory_properties(ctx.gpu);
            let index = props.memory_types[..props.memory_type_count as usize]
                .iter()
                .enumerate()
                .position(|(i, ty)| {
                    req.memory_type_bits & (1 << i) != 0
                        && ty
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                        && !ty
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::LAZILY_ALLOCATED)
                })
                .ok_or("no device-local Metal mailbox memory")?;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index as u32);
            mailbox.memory = device
                .allocate_memory(&alloc, None)
                .map_err(|_| "allocating Metal mailbox")?;
            device
                .bind_image_memory(mailbox.image, mailbox.memory, 0)
                .map_err(|_| "binding Metal mailbox")?;
            let ext = ash::ext::metal_objects::Device::new(ctx.instance(), device);
            let mut texture = vk::ExportMetalTextureInfoEXT::default()
                .image(mailbox.image)
                .plane(vk::ImageAspectFlags::PLANE_0);
            let mut objects = vk::ExportMetalObjectsInfoEXT::default().push_next(&mut texture);
            (ext.fp().export_metal_objects_ext)(device.handle(), &mut objects);
            mailbox.texture = texture.mtl_texture;
            output.check_metal_texture(mailbox.texture, size.0, size.1, bgra)?;
            Ok(mailbox)
        }
    }

    fn receive(&mut self, output: &Output) -> Result<Frame, String> {
        if self.source.is_none() {
            // SAFETY: A successful Vulkan fence covers the entire texture. We
            // wait for the display copy before reuse and before freeing memory.
            self.source = Some(unsafe {
                output.metal_source(self.texture, self.size.0, self.size.1, self.bgra)?
            });
        }
        self.source.as_mut().unwrap().receive()
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        drop(self.source.take());
        // SAFETY: Both transfers retired and the session device is still live.
        unsafe {
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

pub(super) unsafe fn copy(
    device: &Device,
    command: vk::CommandBuffer,
    (source, layout): (vk::Image, vk::ImageLayout),
    region: vk::BufferImageCopy,
    image: vk::Image,
    flip: bool,
) {
    let range = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1);
    let barrier = vk::ImageMemoryBarrier::default()
        .image(image)
        .subresource_range(range)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let dst = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
    let copy = vk::ImageCopy::default()
        .src_subresource(region.image_subresource)
        .dst_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        )
        .extent(region.image_extent);
    // SAFETY: The caller has acquired both resources. Discard the entire old
    // mailbox. Raw copies preserve encoded bytes across format/view changes.
    unsafe {
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier
                .new_layout(dst)
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
        );
        if flip && copy.extent.height > 1 {
            let height = copy.extent.height;
            let rows = (0..height)
                .map(|y| {
                    let mut row = copy;
                    row.extent.height = 1;
                    row.src_offset.y = y as i32;
                    row.dst_offset.y = (height - y - 1) as i32;
                    row
                })
                .collect::<Vec<_>>();
            device.cmd_copy_image(command, source, layout, image, dst, &rows);
        } else {
            device.cmd_copy_image(command, source, layout, image, dst, &[copy]);
        }
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::ALL_COMMANDS,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier
                .old_layout(dst)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::MEMORY_READ)],
        );
    }
}
