use std::time::Duration;

use super::*;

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
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let mut renderer = Renderer::new(&adapter, format)?;
        renderer.upload((1, 1, &BLACK))?;
        renderer.upload((2, 2, [RED, GREEN, BLUE, GREY].as_flattened()))?;
        let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 6,
                height: 4,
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
