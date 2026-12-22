use super::*;
use crate::{Primitive, Rect};

// Noop validates the pass and resource bindings, not the resulting pixels.
#[test]
fn repeated_artwork_reuses_one_texture_across_paint_positions_and_frames() {
    use crate::{Viewport, column, image, text};

    let (device, queue) = wgpu::Device::noop(&Default::default());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&device, format);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());
    let mut ui = crate::tests::ui();
    let viewport = Viewport::new(256, 256, 256.0, 1.0).unwrap();
    let pixels: std::sync::Arc<[u8]> = vec![128; 512 * 512 * 4].into();
    let thumbnail = || image::<()>(512, 512, pixels.clone()).width(8.0).height(8.0);
    // Images interleaved with glyphs must preserve their paint positions.
    let frame = ui.layout(
        viewport,
        column([
            thumbnail(),
            thumbnail(),
            thumbnail(),
            text("A", 16.0),
            thumbnail(),
            thumbnail(),
            thumbnail(),
            thumbnail(),
            text("A", 16.0),
        ]),
    );
    renderer
        .render_to_view(
            &device,
            &queue,
            &view,
            &mut ui,
            &frame,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        )
        .unwrap();
    assert_eq!(renderer.pages.len(), 1);
    assert_eq!(renderer.pages[0].range, 0..9);
    assert_eq!(renderer.images.len(), 1);
    assert_eq!(
        renderer.image_draws.iter().map(|i| i.0).collect::<Vec<_>>(),
        [0, 1, 2, 4, 5, 6, 7]
    );
    let artwork = renderer.images.values().next().unwrap().1.texture.clone();
    let first = renderer.pages[0].texture.clone();
    assert_eq!(first.format(), format);

    let mut canvas = ui.canvas::<()>(viewport);
    canvas.transformed_image(
        Rect {
            x: 16.,
            y: 12.,
            width: 16.,
            height: 16.,
        },
        512,
        512,
        pixels.clone(),
        crate::ImageTransform {
            degrees: -32.,
            flip_y: true,
            opacity: [0.6, 0.],
            ..Default::default()
        },
    );
    let frame = canvas.finish();
    renderer
        .render_to_view(&device, &queue, &view, &mut ui, &frame, wgpu::LoadOp::Load)
        .unwrap();
    assert_eq!(renderer.pages.len(), 1);
    assert_eq!(renderer.pages[0].range, 0..1);
    assert_eq!(renderer.pages[0].texture, first);
    assert_eq!(renderer.images.values().next().unwrap().1.texture, artwork);

    // A fresh video frame can upload into the retired image's texture.
    let frame = ui.layout(
        viewport,
        image::<()>(512, 512, vec![255; 512 * 512 * 4].into()),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    assert_eq!(renderer.images.values().next().unwrap().1.texture, artwork);
    assert_eq!(renderer.images.values().next().unwrap().0[0], 255);

    let frame = ui.layout(viewport, column::<()>([]));
    renderer
        .render_to_view(&device, &queue, &view, &mut ui, &frame, wgpu::LoadOp::Load)
        .unwrap();
    assert!(renderer.pages.is_empty());
    assert!(renderer.images.is_empty());
}

#[test]
fn repeated_glyphs_grow_instances_not_pages_and_skip_clipped_or_oversized_ink() {
    let (device, queue) = wgpu::Device::noop(&Default::default());
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = crate::tests::ui();
    let viewport = crate::Viewport::new(640, 480, 480.0, 1.0).unwrap();
    let mut frame = ui.layout(viewport, crate::text::<()>("W", 128.0));
    let Primitive::Glyph {
        key,
        x,
        y,
        clip,
        color,
    } = frame.paint.pop().unwrap()
    else {
        panic!("expected a glyph")
    };
    let glyph = |key, clip| Primitive::Glyph {
        key,
        x,
        y,
        clip,
        color,
    };
    let mut oversized = key;
    oversized.font_size_bits = 2049.0_f32.to_bits();
    frame.paint.push(glyph(oversized, clip));
    frame.paint.push(glyph(key, Rect::default()));
    frame.paint.extend((0..257).map(|_| glyph(key, clip)));
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    assert_eq!(renderer.viewport, [640, 480]);
    assert_eq!(renderer.pages.len(), 1);
    assert_eq!(renderer.pages[0].texture.format(), format);
    assert_eq!(renderer.pages[0].range, 0..257);
    let grown = renderer.instances.clone();
    assert!(grown.size() >= 257 * size_of::<Quad>() as u64);

    let frame = ui.layout(
        viewport,
        crate::spacer::<()>()
            .background(crate::Color::BLACK)
            .radius(4.0),
    );
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    assert_eq!(renderer.pages[0].range, 0..1);
    assert_eq!(renderer.instances, grown);
}

#[test]
fn instance_limit_counts_only_visible_quads_and_preserves_the_last_valid_frame() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_buffer_size: 256 * size_of::<Quad>() as u64,
            ..Default::default()
        },
        ..Default::default()
    });
    let mut renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut ui = crate::tests::ui();
    let viewport = crate::Viewport::new(256, 256, 256.0, 1.0).unwrap();
    let mut frame = ui.layout(viewport, crate::column::<()>([]));
    let rect = |x| {
        let bounds = Rect {
            x,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        };
        Primitive::Rect {
            bounds,
            clip: bounds,
            color: crate::Color::WHITE,
            radius: 0.0,
        }
    };
    frame.paint.extend((0..=256).map(|x| rect(x as f32)));
    renderer.prepare(&device, &queue, &mut ui, &frame).unwrap();
    assert_eq!(renderer.pages[0].range, 0..256);

    frame.paint.push(rect(0.0));
    let error = renderer
        .prepare(&device, &queue, &mut ui, &frame)
        .unwrap_err();
    assert!(error.contains("instance buffer capacity"));
    assert_eq!(renderer.pages[0].range, 0..256);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn aperture_preserves_the_underlying_target_across_texture_changes() {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    let mut ui = crate::tests::ui();
    let mut frame = ui.layout(
        crate::Viewport::new(64, 32, 16., 1.).unwrap(),
        crate::image::<()>(1, 1, [0, 255, 0, 255].into()).background(crate::Color::WHITE),
    );
    frame.aperture = 12.;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 64,
            height: 32,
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
    renderer
        .render_to_view(
            &device,
            &queue,
            &target.create_view(&Default::default()),
            &mut ui,
            &frame,
            wgpu::LoadOp::Clear(wgpu::Color::RED),
        )
        .unwrap();
    let pixels = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &pixels,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(256),
                ..Default::default()
            },
        },
        target.size(),
    );
    let submission_index = queue.submit([encoder.finish()]);
    pixels
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    let rgba = pixels.slice(..).get_mapped_range().unwrap();
    for (i, &pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let dx = (i % 64) as f32 - 31.5;
        let dy = (i / 64) as f32 - 15.5;
        let inside = dx * dx + dy * dy < 144.;
        assert_eq!(
            pixel,
            if inside {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            },
            "pixel {i}"
        );
    }
}
