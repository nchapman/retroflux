use std::sync::Mutex;
use std::time::Duration;

use super::*;

// Concurrent instance creation can crash the Linux Vulkan loader during
// extension enumeration. Exercise one GPU lifetime at a time, like the player.
static GPU: Mutex<()> = Mutex::new(());

// 2x2 source, doubled into a 6x4 target, with one black column on each side.
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREY: [u8; 4] = [128, 128, 128, 255];
const STRIDE: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_output_preserves_colors_orientation_and_black_bars() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let mut renderer = Renderer::new(&adapter, format)?;
        renderer.upload((1, 1, &BLACK))?;
        renderer.upload((2, 2, [RED, GREEN, BLUE, GREY].as_flattened()))?;
        let target = render_target(&renderer, format, 6, 4);
        renderer.render(
            &target.create_view(&Default::default()),
            (6, 4),
            Geometry {
                width: 2,
                height: 2,
                aspect_ratio: None,
            },
            Scale::Integer,
        )?;
        let buffer = readback(&renderer, &target)?;
        let pixels = buffer.slice(..).get_mapped_range()?;
        let top = [BLACK, RED, RED, GREEN, GREEN, BLACK];
        let bottom = [BLACK, BLUE, BLUE, GREY, GREY, BLACK];
        for (actual, expected) in pixels
            .as_chunks::<{ STRIDE as usize }>()
            .0
            .iter()
            .zip([top, top, bottom, bottom])
        {
            assert_eq!(&actual[..24], expected.as_flattened(), "{format:?}");
        }
    }
    Ok(())
}

#[test]
fn notification_normalizes_case_and_replaces_unknown_glyphs() {
    assert_eq!(
        notification::rasterize("Slot: 2★"),
        notification::rasterize("SLOT: 2?")
    );
    assert_ne!(notification::rasterize("1"), notification::rasterize("2"));
}

#[test]
fn notification_stays_inside_small_surfaces() {
    for size in [(1, 1), (100, 10), (320, 240), (1920, 1080)] {
        let rect = notification::viewport(size, (483, 11));
        assert!(rect.width > 0 && rect.x + rect.width <= size.0);
        assert!(rect.height > 0 && rect.y + rect.height <= size.1);
    }
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_notification_changes_without_replacing_the_frame() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&adapter, format)?;
    let target = render_target(&renderer, format, 64, 64);
    let view = target.create_view(&Default::default());
    let geometry = Geometry {
        width: 1,
        height: 1,
        aspect_ratio: None,
    };
    renderer.upload((1, 1, &RED))?;
    let draw = |renderer: &mut Renderer| -> Result<Vec<[u8; 4]>> {
        renderer.render(&view, (64, 64), geometry, Scale::Integer)?;
        let buffer = readback(renderer, &target)?;
        let pixels = buffer.slice(..).get_mapped_range()?;
        Ok(pixels.as_chunks::<4>().0.to_vec())
    };
    let original = draw(&mut renderer)?;
    renderer.set_notification(Some("l"));
    let overlay = draw(&mut renderer)?;
    assert_eq!(overlay[0], RED);
    assert_eq!(overlay[34 * 64 + 8], BLACK);
    // First ink pixel of the L, after the doubled padding.
    assert_eq!(overlay[38 * 64 + 12], [255; 4]);
    assert_eq!(draw(&mut renderer)?, overlay);
    renderer.set_notification(Some("I"));
    assert_eq!(draw(&mut renderer)?[38 * 64 + 12], BLACK);
    renderer.set_notification(None);
    assert_eq!(draw(&mut renderer)?, original);
    Ok(())
}

fn render_target(
    renderer: &Renderer,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    renderer.device.create_texture(&wgpu::TextureDescriptor {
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
    })
}

fn readback(renderer: &Renderer, target: &wgpu::Texture) -> Result<wgpu::Buffer> {
    let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(STRIDE * target.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(STRIDE),
                ..Default::default()
            },
        },
        target.size(),
    );
    let submission_index = renderer.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    renderer.device.poll(wgpu::PollType::Wait {
        submission_index,
        timeout: Some(Duration::from_secs(10)),
    })?;
    rx.try_recv()??;
    Ok(buffer)
}
