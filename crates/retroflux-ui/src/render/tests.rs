use super::*;

fn mask(atlas: &mut Atlas, width: u32, height: u32, alpha: u8) -> Result<[f32; 4], String> {
    atlas.insert(
        width,
        height,
        SwashContent::Mask,
        &vec![alpha; (width * height) as usize],
    )
}

#[test]
fn new_row_starts_below_the_tallest_glyph() {
    let mut atlas = Atlas::default();
    mask(&mut atlas, 1, 2, 80).unwrap();
    mask(&mut atlas, SIDE - 1, 1, 120).unwrap();
    assert_eq!(mask(&mut atlas, 1, 1, 200).unwrap(), [0.0, 2.0, 1.0, 1.0]);
    assert_eq!(atlas.pixels[SIDE as usize], [255, 255, 255, 80]);
    assert_eq!(atlas.pixels[2 * SIDE as usize], [255, 255, 255, 200]);
}

#[test]
fn atlas_rejects_oversized_glyphs_and_overflow() {
    let mut atlas = Atlas::default();
    assert!(mask(&mut atlas, SIDE + 1, 1, 255).is_err());
    mask(&mut atlas, SIDE, 1, 255).unwrap();
    assert!(mask(&mut atlas, 1, SIDE, 255).is_err());
}

#[test]
fn color_rows_preserve_straight_alpha_and_neighboring_masks() {
    let mut atlas = Atlas::default();
    mask(&mut atlas, 1, 2, 80).unwrap();
    let region = atlas
        .insert(1, 2, SwashContent::Color, &[255, 0, 0, 128, 0, 255, 0, 0])
        .unwrap();
    assert_eq!(region, [1.0, 0.0, 1.0, 2.0]);
    assert_eq!(atlas.pixels[1], [255, 0, 0, 128]);
    assert_eq!(atlas.pixels[SIDE as usize], [255, 255, 255, 80]);
    assert_eq!(atlas.pixels[SIDE as usize + 1], [0, 255, 0, 0]);
}

// Noop validates the pass and resource bindings, not the resulting pixels.
#[test]
fn glyph_cache_is_local_to_each_page_and_smaller_frames_reuse_the_first_page() {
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
    // Three thumbnails leave room for text. Four more fill the next page
    // exactly, so the repeated glyph needs a fresh raster on a third page.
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
    assert_eq!(renderer.pages.len(), 3);
    assert_eq!(renderer.pages[0].range, 0..4);
    assert_eq!(renderer.pages[1].range, 4..8);
    assert_eq!(renderer.pages[2].range, 8..9);
    let first = renderer.pages[0].texture.clone();
    assert_eq!(first.format(), format);

    let frame = ui.layout(viewport, thumbnail());
    renderer
        .render_to_view(&device, &queue, &view, &mut ui, &frame, wgpu::LoadOp::Load)
        .unwrap();
    assert_eq!(renderer.pages.len(), 1);
    assert_eq!(renderer.pages[0].range, 0..1);
    assert_eq!(renderer.pages[0].texture, first);

    let frame = ui.layout(viewport, column::<()>([]));
    renderer
        .render_to_view(&device, &queue, &view, &mut ui, &frame, wgpu::LoadOp::Load)
        .unwrap();
    assert!(renderer.pages.is_empty());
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
