#![cfg(feature = "gpu")]

use retroflux_ui::{Renderer, Ui, Viewport, column, image, text};

#[test]
#[ignore = "requires a GPU adapter"]
fn large_type_can_span_multiple_glyph_pages_in_one_overlay() {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = Ui::with_font(
        "Inter Tight",
        include_bytes!("../fonts/InterTight.ttf").to_vec(),
    );
    let viewport = Viewport::new(3840, 2160, 480.0, 1.25).unwrap();
    let lines = [
        "ABCDEFGHIJK",
        "LMNOPQRSTU",
        "VWXYZ01234",
        "56789abcdef",
        "ghijklmnopq",
        "rstuvwxyz",
    ];
    let frame = ui.layout(
        viewport,
        column(lines.map(|line| text::<()>(line, 48.0))).bold(),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();

    // Every line should have ink, even after a page boundary, and untouched
    // pixels must retain the host background.
    let pixels = render_strip(&device, &queue, &renderer, format, 3840, 2160);
    for line in pixels.as_chunks::<{ 1024 * 338 }>().0 {
        let rgba = line.as_chunks::<4>().0;
        assert!(rgba.contains(&[255, 255, 255, 255]));
        assert!(rgba.contains(&[255, 0, 0, 255]));
    }

    // One oversized glyph must not prevent preparation of the remaining UI.
    let frame = ui.layout(
        viewport,
        column([text::<()>("W", 280.0), text("Back", 26.0)]),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter"]
fn thumbnails_scale_with_nearest_neighbors_and_blend_straight_alpha() {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = Ui::default();
    let pixels = [0, 255, 0, 255, 0, 0, 255, 128, 0, 0, 0, 0, 12, 34, 56, 255];
    let frame = ui.layout(
        Viewport::new(256, 4, 4.0, 1.0).unwrap(),
        column([image::<()>(2, 2, pixels.into()).width(6.0).height(4.0)]),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    let pixels = render_strip(&device, &queue, &renderer, format, 256, 4);
    for (y, row) in pixels.as_chunks::<1024>().0.iter().enumerate() {
        let rgba = row.as_chunks::<4>().0;
        let red = [255, 0, 0, 255];
        if y < 2 {
            assert_eq!(rgba[..3], [[0, 255, 0, 255]; 3]);
            assert_eq!(rgba[3..6], [[127, 0, 128, 255]; 3]);
        } else {
            assert_eq!(rgba[..3], [red; 3]);
            assert_eq!(rgba[3..6], [[12, 34, 56, 255]; 3]);
        }
        assert_eq!(rgba[6], red);
    }
}

// Read the leftmost 256 pixels of each scanline.
fn render_strip(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &Renderer,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = output.create_view(&Default::default());
    for _ in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.draw(&mut pass);
        drop(pass);
        queue.submit([encoder.finish()]);
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    let strip = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 1024 * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &strip,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(1024),
                ..Default::default()
            },
        },
        wgpu::Extent3d {
            width: 256,
            ..output.size()
        },
    );
    let submission_index = queue.submit([encoder.finish()]);
    strip
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    strip.slice(..).get_mapped_range().unwrap().to_vec()
}
