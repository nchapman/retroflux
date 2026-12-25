//! Unpaced core-image → display-lease transfer, without a window or game.
use std::cell::Cell;
use std::ptr;
use std::time::{Duration, Instant};

use ash::vk;
use retroflux_gpu::Output;

use super::{Negotiation, Vulkan, abi::Image};

thread_local! {
    pub(super) static FENCE_WAIT: Cell<Option<Duration>> = const { Cell::new(None) };
}

#[test]
#[ignore = "requires Vulkan external FDs; run mise run vulkan:bench"]
fn benchmark_vulkan_transfer() {
    let output = output();
    for (width, height) in [(640, 480), (1280, 960), (1920, 1080), (3840, 2160)] {
        with_source(
            output.clone(),
            width,
            height,
            vk::Format::R8G8B8A8_UNORM,
            |backend| {
                for flip in [false, true] {
                    sample(backend, width, height, flip);
                }
            },
        );
    }
}

#[test]
#[ignore = "requires Vulkan external FDs on the first enumerated device"]
fn producer_waits_for_slot_reuse_not_the_just_submitted_frame() {
    with_source(output(), 7, 131, vk::Format::R8G8B8A8_UNORM, |backend| {
        for n in 1..=6 {
            FENCE_WAIT.set(None);
            let frame = backend.render(7, 131, false).unwrap().unwrap();
            let waited = FENCE_WAIT.get().is_some();
            // Check pixels before asserting so even a failing implementation
            // has finished reading the fixture's source before teardown.
            check_pixels(&frame, 7, 131, false);
            assert_eq!(waited, n >= 3, "submission {n}");
        }
    });
}

#[test]
#[ignore = "requires Vulkan external FDs on the first enumerated device"]
fn duplicates_retire_only_the_slot_about_to_be_reused() {
    with_source(output(), 7, 131, vk::Format::R8G8B8A8_UNORM, |backend| {
        let frame = backend.render(7, 131, false).unwrap().unwrap();
        FENCE_WAIT.set(None);
        backend.repeat().unwrap();
        assert!(FENCE_WAIT.get().is_none());
        backend.repeat().unwrap();
        assert!(FENCE_WAIT.get().is_some());
        FENCE_WAIT.set(None);
        backend.drain().unwrap();
        assert!(FENCE_WAIT.get().is_none());
        check_pixels(&frame, 7, 131, false);
    });
}

#[test]
#[ignore = "requires Vulkan external FDs on the first enumerated device"]
fn flipped_bgra_lease_survives_orientation_changes() {
    // A direct blit from this core image would swap R/B before the BGRA
    // display lease interprets them, and the center row must stay put.
    with_source(output(), 7, 131, vk::Format::B8G8R8A8_UNORM, |backend| {
        let flipped = backend.render(7, 131, true).unwrap().unwrap();
        let normal = backend.render(7, 131, false).unwrap().unwrap();
        let again = backend.render(7, 131, true).unwrap().unwrap();
        check_pixels(&flipped, 7, 131, true);
        check_pixels(&normal, 7, 131, false);
        check_pixels(&again, 7, 131, true);
    });
}

fn output() -> Output {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    Output::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap()
}

fn with_source(
    output: Output,
    width: u32,
    height: u32,
    format: vk::Format,
    run: impl FnOnce(&Vulkan),
) {
    let mut backend = Vulkan::new().unwrap();
    backend.prepare(Negotiation::default()).unwrap();
    backend.connect(output).unwrap();
    with_image(
        &backend,
        width,
        height,
        format,
        vk::ImageUsageFlags::empty(),
        |_| run(&backend),
    );
}

pub(super) fn with_image(
    backend: &Vulkan,
    width: u32,
    height: u32,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
    run: impl FnOnce(&Image<'_>),
) {
    let session = backend.active.as_ref().unwrap();
    let api = &session.interface;
    let device = &session.context.device;
    let extent = vk::Extent3D {
        width,
        height,
        depth: 1,
    };
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(extent)
        .mip_levels(1)
        .array_layers(2)
        .samples(vk::SampleCountFlags::TYPE_1)
        .flags(vk::ImageCreateFlags::MUTABLE_FORMAT)
        .usage(
            vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::SAMPLED
                | usage,
        );
    // SAFETY: One producer on the negotiated device. The two image layers
    // are disjoint and all producer resources survive through the last sync.
    unsafe {
        let image = device.create_image(&info, None).unwrap();
        let req = device.get_image_memory_requirements(image);
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(req.memory_type_bits.trailing_zeros());
        let memory = device.allocate_memory(&alloc, None).unwrap();
        device.bind_image_memory(image, memory, 0).unwrap();
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .format(format)
            .view_type(vk::ImageViewType::TYPE_2D)
            .subresource_range(range);
        let layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let source = Image {
            view: device.create_image_view(&info, None).unwrap(),
            info,
            layout,
        };
        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(api.family),
                None,
            )
            .unwrap();
        let cmd = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
            .unwrap()[0];
        device
            .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
            .unwrap();
        let transfer = vk::PipelineStageFlags::TRANSFER;
        let general = vk::ImageLayout::GENERAL;
        let barrier = vk::ImageMemoryBarrier::default()
            .image(image)
            .subresource_range(range.layer_count(2))
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .new_layout(general)
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
        device.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            transfer,
            Default::default(),
            &[],
            &[],
            &[barrier],
        );
        for (layer, float32) in [(0, [1., 0.5, 0., 1.]), (1, [0., 0., 1., 1.])] {
            device.cmd_clear_color_image(
                cmd,
                image,
                general,
                &vk::ClearColorValue { float32 },
                &[range.base_array_layer(layer)],
            );
        }
        let written = barrier
            .old_layout(general)
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE);
        device.cmd_pipeline_barrier(
            cmd,
            transfer,
            transfer,
            Default::default(),
            &[],
            &[],
            &[written
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::TRANSFER_READ)],
        );
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        let copy = vk::ImageCopy::default()
            .src_subresource(layers.base_array_layer(1))
            .dst_subresource(layers)
            .dst_offset(vk::Offset3D::default().y((height / 2) as i32))
            .extent(vk::Extent3D {
                height: height - height / 2,
                ..extent
            });
        device.cmd_copy_image(cmd, image, general, image, general, &[copy]);
        device.cmd_pipeline_barrier(
            cmd,
            transfer,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            Default::default(),
            &[],
            &[],
            &[written
                .subresource_range(range)
                .new_layout(layout)
                .dst_access_mask(vk::AccessFlags::SHADER_READ)],
        );
        device.end_command_buffer(cmd).unwrap();
        (api.set_command_buffers)(api.handle, 1, &cmd);
        (api.set_image)(api.handle, &source, 0, ptr::null(), api.family);
        // Release the producer before propagating a failed pixel assertion.
        // The backend is never used for another frame after a panic.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&source)));
        backend.drain().unwrap();
        (api.wait_sync_index)(api.handle);
        device.destroy_command_pool(pool, None);
        device.destroy_image_view(source.view, None);
        device.destroy_image(image, None);
        device.free_memory(memory, None);
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    }
}

fn sample(backend: &Vulkan, width: u32, height: u32, flip: bool) {
    let render = || {
        backend
            .render(width, height, flip)
            .unwrap()
            .expect("GPU transfer required")
    };
    for _ in 0..30 {
        render();
    }
    let mut frames = Vec::with_capacity(180);
    let mut waits = Vec::with_capacity(180);
    for _ in 0..180 {
        FENCE_WAIT.set(None);
        let start = Instant::now();
        render();
        frames.push(start.elapsed());
        waits.push(FENCE_WAIT.get().unwrap_or_default());
    }
    // Mapping is deliberately outside the timed interval. Check every pixel,
    // including the split, to catch broken flips and accidental sRGB conversion.
    check_pixels(&render(), width, height, flip);
    frames.sort_unstable();
    waits.sort_unstable();
    println!(
        "{width}x{height} flip={flip} transfer us p50/p95/p99={}/{}/{} fence us p50/p95={}/{}",
        frames[89].as_micros(),
        frames[170].as_micros(),
        frames[178].as_micros(),
        waits[89].as_micros(),
        waits[170].as_micros()
    );
}

fn check_pixels(frame: &retroflux_gpu::Frame, width: u32, height: u32, flip: bool) {
    let pixels = frame.pixels().unwrap();
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    for (row, bytes) in pixels.chunks_exact(width as usize * 4).enumerate() {
        let y = if flip {
            height - 1 - row as u32
        } else {
            row as u32
        };
        let expected = if y < height / 2 {
            [255, 128, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        assert!(
            bytes.as_chunks::<4>().0.iter().all(|p| *p == expected),
            "row {row}"
        );
    }
}
