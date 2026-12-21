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
    let frame = ui.layout(
        Viewport::new(256, 4, 4.0, 1.0).unwrap(),
        column([thumbnail().width(6.0).height(4.0)]),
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

fn thumbnail() -> retroflux_ui::Element<'static, ()> {
    let pixels = [0, 255, 0, 255, 0, 0, 255, 128, 0, 0, 0, 0, 12, 34, 56, 255];
    image(2, 2, pixels.into())
}

#[cfg(feature = "software")]
#[test]
#[ignore = "requires a GPU adapter"]
fn software_matches_unorm_preview_and_notification() {
    use retroflux_ui::{Color, SoftwareRenderer};

    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = Ui::with_font(
        "Inter Tight",
        include_bytes!("../fonts/InterTight.ttf").to_vec(),
    );
    let frame = ui.layout(
        Viewport::new(256, 96, 96.0, 1.0).unwrap(),
        column([
            column([thumbnail().width(64.0).height(32.0)]).width(51.0),
            text("State saved", 23.0)
                .padding(6.0)
                .center_text()
                .color(Color([182, 250, 239, 215]))
                .background(Color([19, 38, 87, 196]))
                .radius(15.5),
        ])
        .gap(4.0)
        .padding(5.0),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    let gpu = render_strip(&device, &queue, &renderer, format, 256, 96);
    let mut cpu = vec![0xf800; 256 * 96];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut cpu, 256)
        .unwrap();

    assert_matches_rgb565(&cpu, &gpu);
}

#[cfg(feature = "software")]
fn assert_matches_rgb565(cpu: &[u16], gpu: &[u8]) {
    assert_eq!(cpu.len() * 4, gpu.len());
    // Allow one RGB565 step per channel for intermediate quantization when
    // compositing translucent ink over the rounded notification background.
    for (i, (&pixel, rgba)) in cpu.iter().zip(gpu.as_chunks::<4>().0).enumerate() {
        let rgb = [pixel >> 11, (pixel >> 5) & 63, pixel & 31];
        for ((channel, &reference), max) in rgb.into_iter().zip(rgba).zip([31, 63, 31]) {
            let expected = (u16::from(reference) * max + 127) / 255;
            assert!(
                channel.abs_diff(expected) <= 1,
                "({}, {}): RGB565 {rgb:?} vs RGBA8 {rgba:?}",
                i % 256,
                i / 256
            );
        }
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

#[test]
#[ignore = "requires a GPU adapter"]
fn canvas_artwork_keeps_its_pixels_and_paint_order_when_scrolled() {
    use retroflux_ui::{Color, Rect};
    use std::sync::Arc;

    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = Ui::default();
    let viewport = Viewport::new(256, 1, 1., 1.).unwrap();
    let images: Vec<Arc<[u8]>> = (0..32)
        .map(|i| [i, 99, 0, 255].repeat(256 * 256).into())
        .collect();
    let rect = |x, width| Rect {
        x,
        y: 0.,
        width,
        height: 1.,
    };
    for offset in [0, 3] {
        let mut canvas = ui.canvas::<()>(viewport);
        canvas.fill(rect(0., 256.), Color::WHITE, 0.);
        for i in 0..32 {
            let x = (i * 8) as f32;
            canvas.set_clip(Some(rect(x, 7.)));
            canvas.image(rect(x, 8.), 256, 256, images[(i + offset) % 32].clone());
            canvas.fill(rect(x, 1.), Color::BLACK, 0.);
        }
        let frame = canvas.finish();
        renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
        let pixels = render_strip(&device, &queue, &renderer, format, 256, 1);
        for (i, cell) in pixels.as_chunks::<32>().0.iter().enumerate() {
            let rgba = cell.as_chunks::<4>().0;
            assert_eq!(rgba[0], Color::BLACK.0);
            assert_eq!(rgba[1..7], [[((i + offset) % 32) as u8, 99, 0, 255]; 6]);
            assert_eq!(rgba[7], Color::WHITE.0);
        }
    }
}

#[cfg(feature = "software")]
#[test]
#[ignore = "requires a GPU adapter"]
fn carousel_screenshot_matches_rgb565_at_rotated_and_reflected_edges() {
    use retroflux_ui::{ImageTransform, Rect, SoftwareRenderer};
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = Ui::default();
    let mut canvas = ui.canvas::<()>(Viewport::new(256, 64, 64., 1.).unwrap());
    let artwork: std::sync::Arc<[u8]> = [
        0, 255, 0, 255, 0, 0, 255, 128, 0, 0, 255, 255, 255, 255, 255, 255,
    ]
    .into();
    canvas.set_clip(Some(Rect {
        x: 0.,
        y: 1.,
        width: 250.,
        height: 62.,
    }));
    for (x, degrees, flip_y) in [
        (10., 90., false),
        (64., 0., true),
        (140., -28., true),
        (220., 37., false),
    ] {
        canvas.transformed_image(
            Rect {
                x,
                y: 10.,
                width: 40.,
                height: 44.,
            },
            2,
            2,
            artwork.clone(),
            ImageTransform {
                degrees,
                flip_y,
                opacity: if flip_y { [0.8, 0.] } else { [1.; 2] },
                ..Default::default()
            },
        );
    }
    let mut frame = canvas.finish();
    frame.translate(-2., 1.);
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    let gpu = render_strip(&device, &queue, &renderer, format, 256, 64);
    let rgba = gpu.as_chunks::<4>().0;
    // Quarter turn: exact half-open edges and the two source rows reversed across x.
    let red = [255, 0, 0, 255];
    assert_eq!(rgba[12 * 256 + 6], red);
    let row = &rgba[13 * 256..14 * 256];
    assert_eq!(row[5], red);
    assert_eq!(row[6..28], [[0, 0, 255, 255]; 22]);
    assert_eq!(row[28..50], [[0, 255, 0, 255]; 22]);
    assert_eq!(row[50], red);
    assert_eq!(rgba[53 * 256 + 6], red);
    let mut cpu = vec![0xf800; 256 * 64];
    SoftwareRenderer::default()
        .draw(&mut ui, &frame, &mut cpu, 256)
        .unwrap();
    assert_matches_rgb565(&cpu, &gpu);
}
