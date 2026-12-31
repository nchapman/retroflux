use std::sync::Mutex;
use std::time::Duration;

use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

use super::*;

#[cfg(feature = "slang")]
mod glsl;
mod identity;
mod noop;
#[cfg(feature = "slang")]
mod slang;

#[test]
fn default_presenter_accepts_software_vulkan_for_pixel_frames() {
    assert_eq!(
        window_priority(
            AdapterPolicy::default(),
            "llvmpipe",
            wgpu::DeviceType::Cpu,
            wgpu::Backend::Vulkan
        ),
        Some(0)
    );
}

#[test]
fn window_prefers_real_devices_and_avoids_cpu_vulkan() {
    use wgpu::{
        Backend::{Gl, Vulkan},
        DeviceType::{Cpu, IntegratedGpu, Other},
    };
    let cpu = ("CPU", Cpu, Vulkan);
    let disguised = ("llvmpipe (LLVM)", IntegratedGpu, Vulkan);
    let gl = ("Mali-G31", IntegratedGpu, Gl);
    let unknown = ("unlisted", Other, Vulkan);
    let fallback = ("softpipe", Cpu, Gl);
    let select = |devices: &[(&str, wgpu::DeviceType, wgpu::Backend)]| {
        devices
            .iter()
            .enumerate()
            .filter_map(|(i, &(name, kind, backend))| {
                window_priority(AdapterPolicy::PreferAccelerated, name, kind, backend)
                    .map(|rank| (rank, i))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, i)| i)
    };
    assert_eq!(select(&[cpu, disguised]), None);
    assert_eq!(select(&[cpu, fallback, gl]), Some(2));
    assert_eq!(select(&[cpu, unknown]), Some(1));
    assert_eq!(select(&[cpu, fallback]), Some(1));
    assert_eq!(select(&[gl, unknown]), Some(0));
}

// Concurrent instance creation can crash the Linux Vulkan loader during
// extension enumeration. Exercise one GPU lifetime at a time, like the player.
static GPU: Mutex<()> = Mutex::new(());

// 2x2 source, doubled into a 6x4 target, with one black column on each side.
const BLACK: [u8; 4] = [0, 0, 0, 255];
pub(super) const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREY: [u8; 4] = [128, 128, 128, 255];
pub(super) const SWAP: ShaderPass<'static> = ShaderPass {
    size: PassSize::Source,
    wgsl: "fn effect(uv: vec2f) -> vec4f { return nearest(uv).bgra; }",
};
pub(super) const INVERT: ShaderPass<'static> = ShaderPass {
    size: PassSize::Viewport,
    wgsl: "fn effect(uv: vec2f) -> vec4f { return vec4f(1.0 - nearest(uv).rgb, 1.0); }",
};
const STRIDE: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

pub(super) fn noop_renderer(format: wgpu::TextureFormat) -> Result<Renderer> {
    Renderer::new(&noop_adapter()?, format)
}

pub(super) fn noop_adapter() -> Result<wgpu::Adapter> {
    Ok(noop_gpu(wgpu::Limits::default())?.1)
}

fn noop_gpu(limits: wgpu::Limits) -> Result<(wgpu::Instance, wgpu::Adapter)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions {
                // Noop normally advertises unlimited texture dimensions.
                limits: Some(limits),
                ..wgpu::NoopBackendOptions::enabled()
            },
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Noop);
    Ok((instance, adapter))
}

const SQUARE: Geometry = Geometry {
    width: 1,
    height: 1,
    aspect_ratio: None,
};

pub(super) fn draw(renderer: &mut Renderer, size: (u32, u32)) -> Result<()> {
    let target = render_target(renderer, renderer.output_format, size.0, size.1);
    renderer.render(
        &target.create_view(&Default::default()),
        size,
        SQUARE,
        Scale::Fit,
    )
}

#[test]
fn only_wayland_surfaces_supporting_mailbox_override_auto_vsync() {
    use wgpu::PresentMode::{AutoVsync, Fifo, Immediate, Mailbox};
    assert_eq!(present_mode(true, &[Fifo, Mailbox]), Mailbox);
    assert_eq!(present_mode(true, &[Fifo, Immediate]), AutoVsync);
    assert_eq!(present_mode(false, &[Fifo, Mailbox]), AutoVsync);
}

#[test]
fn a_static_publication_survives_repeated_window_invalidation() -> Result<()> {
    use CurrentSurfaceTexture::{Lost, Occluded, Outdated, Timeout, Validation};
    let (mut tx, mut rx) = crate::frame_channel();
    tx.submit_frame(VideoFrame {
        data: &0x00112233_u32.to_ne_bytes(),
        width: 1,
        height: 1,
        pitch: 4,
        format: PixelFormat::Xrgb8888,
    });
    tx.publish(SQUARE)?;
    let mut recovery = Recovery::default();
    let mut attempts = Vec::new();
    for failures in [
        vec![Outdated, Outdated],
        vec![Lost, Timeout],
        vec![Occluded],
    ] {
        let mut script = failures.into_iter();
        let selected = select_latest(&mut rx, || {
            Ok(recovery
                .acquire(
                    |work| {
                        attempts.push(work);
                        window_image(script.next().unwrap())
                    },
                    |error| error.0,
                )
                .map_err(|(_, message)| message)?)
        })?;
        assert!(selected.is_none());
    }
    assert_eq!(
        attempts,
        [
            Rebuild::None,
            Rebuild::Chain,
            Rebuild::Chain,
            Rebuild::Surface,
            Rebuild::None
        ]
    );
    let (_, video, _) = select_latest(&mut rx, || Ok(Some(())))?.unwrap();
    assert_eq!(
        video.unwrap().take_upload()?.unwrap().2,
        [0x11, 0x22, 0x33, 255]
    );
    assert_eq!(window_image(Validation).unwrap_err().0, Failure::Fatal);
    Ok(())
}

#[test]
fn select_after_a_blocked_drawable_keeps_the_freshest_upload() -> Result<()> {
    let (mut tx, mut rx) = crate::frame_channel();
    assert!(select_latest::<()>(&mut rx, || panic!("no frame to draw"))?.is_none());
    let mut publish = |blue: u8| {
        tx.submit_frame(VideoFrame {
            data: &u32::from(blue).to_ne_bytes(),
            width: 1,
            height: 1,
            pitch: 4,
            format: PixelFormat::Xrgb8888,
        });
        tx.publish(Geometry {
            width: 1,
            height: 1,
            aspect_ratio: Some(f32::from(blue)),
        })
        .unwrap();
    };
    publish(1);
    assert!(select_latest::<()>(&mut rx, || Ok(None))?.is_none());
    let (_, video, geometry) = select_latest(&mut rx, || {
        // Two steps finish while waiting on a busy surface.
        publish(2);
        publish(3);
        Ok(Some(()))
    })?
    .unwrap();
    assert_eq!(video.unwrap().take_upload()?.unwrap().2, [0, 0, 3, 255]);
    assert_eq!(geometry.aspect_ratio, Some(3.0));
    let (_, video, _) = select_latest(&mut rx, || {
        tx.invalidate();
        Ok(Some(()))
    })?
    .unwrap();
    assert!(
        video.is_none(),
        "present black rather than dropping the drawable"
    );
    assert!(rx.latest().is_none());
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_ui_uses_encoded_values_without_changing_shaded_video() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    if !adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::VIEW_FORMATS)
    {
        return Err("GPU test requires alternate texture views".into());
    }
    for ui in [ui::Target::SurfaceView, ui::Target::Staged(None)] {
        check_ui_blending(&adapter, ui)?;
    }
    Ok(())
}

fn check_ui_blending(adapter: &wgpu::Adapter, ui: ui::Target) -> Result<()> {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let renderer = Renderer::new(adapter, format)?;
    let size = (4, 4);
    let views = if matches!(ui, ui::Target::SurfaceView) {
        &[wgpu::TextureFormat::Rgba8Unorm][..]
    } else {
        &[]
    };
    let target = render_target_with_views(&renderer, format, 4, 4, views);
    let mut presenter = Presenter {
        target: Target::Texture(target.clone()),
        ui,
        renderer,
        scale: Scale::Fit,
    };
    // The UI pass must see the stored bytes, not decoded light intensity.
    // Writing the Studio row color catches sRGB encoding even with no video.
    presenter.draw_ui(
        size,
        None,
        |device, queue, _, view| {
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 35. / 255.,
                            g: 37. / 255.,
                            b: 43. / 255.,
                            a: 1.,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            queue.submit([encoder.finish()]);
            Ok(())
        },
        || {},
    )?;
    let pixel = |p: &Presenter| -> Result<[u8; 4]> {
        let buffer = readback(&p.renderer, &target)?;
        Ok(buffer.slice(..).get_mapped_range()?[..4].try_into()?)
    };
    assert_eq!(pixel(&presenter)?, [35, 37, 43, 255]);

    let mut video = SoftwareVideo::default();
    video.submit_frame(VideoFrame {
        data: &0x004080c0_u32.to_ne_bytes(),
        width: 1,
        height: 1,
        pitch: 4,
        format: PixelFormat::Xrgb8888,
    });
    presenter.set_shader_passes(&[SWAP])?;
    presenter.draw(size, &mut video, SQUARE, || {})?;
    assert_eq!(pixel(&presenter)?, [192, 128, 64, 255]);
    presenter.draw_ui(
        size,
        Some((&mut video, SQUARE)),
        |_, _, ui_format, _| {
            assert_eq!(ui_format, wgpu::TextureFormat::Rgba8Unorm);
            Ok(())
        },
        || {},
    )?;
    assert_eq!(pixel(&presenter)?, [192, 128, 64, 255]);
    Ok(())
}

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
        assert!(rect.width > 0 && rect.x as u32 + rect.width <= size.0);
        assert!(rect.height > 0 && rect.y as u32 + rect.height <= size.1);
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
    renderer.set_shader_passes(&[INVERT])?;
    let original = draw(&mut renderer)?;
    renderer.set_notification(Some("l"));
    let overlay = draw(&mut renderer)?;
    assert_eq!(overlay[0], [0, 255, 255, 255]);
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

// Fit a square image with one black column at either edge. Read back the
// top row including the bars, but not the buffer's alignment padding.
fn draw_row(renderer: &mut Renderer, side: u32) -> Result<Vec<[u8; 4]>> {
    let width = side + 2;
    let target = render_target(renderer, renderer.output_format, width, side);
    renderer.render(
        &target.create_view(&Default::default()),
        (width, side),
        Geometry {
            width: 1,
            height: 1,
            aspect_ratio: None,
        },
        Scale::Fit,
    )?;
    let buffer = readback(renderer, &target)?;
    let pixels = buffer.slice(..).get_mapped_range()?;
    Ok(pixels.as_chunks::<4>().0[..width as usize].to_vec())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_passes_use_source_then_fitted_viewport_and_resize_on_repeats() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let mut renderer = Renderer::new(&adapter, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    let mask = ShaderPass {
        size: PassSize::Source,
        wgsl: "fn effect(uv: vec2f) -> vec4f {
            return select(vec4f(0, 0, 0, 1), nearest(uv), uv.x < 0.3);
        }",
    };
    let edge = ShaderPass {
        size: PassSize::Viewport,
        wgsl: "fn effect(uv: vec2f) -> vec4f {
            return select(nearest(uv), vec4f(0, 1, 0, 1), uv.x > 0.8);
        }",
    };
    let swap_green_blue = ShaderPass {
        size: PassSize::Viewport,
        wgsl: "fn effect(uv: vec2f) -> vec4f { return nearest(uv).rbga; }",
    };
    let output = ShaderPass {
        size: PassSize::Viewport,
        wgsl: "fn effect(uv: vec2f) -> vec4f {
            let color = nearest(uv);
            return select(color, color.bgra, textureDimensions(pixels).x == 4u);
        }",
    };
    // Three source passes exercise target reuse. Mask one of two source
    // columns. The viewport intermediates paint the last column green,
    // then swap green and blue. Direct output swaps red and blue at width 4.
    renderer.set_shader_passes(&[SWAP, SWAP, mask, edge, swap_green_blue, output])?;
    renderer.upload((2, 2, [RED; 4].as_flattened()))?;
    let small = [BLACK, BLUE, BLUE, BLACK, RED, BLACK];
    assert_eq!(draw_row(&mut renderer, 4)?, small);
    assert_eq!(draw_row(&mut renderer, 4)?, small);
    let large = [BLACK, RED, RED, RED, BLACK, BLACK, BLUE, BLACK];
    assert_eq!(draw_row(&mut renderer, 6)?, large);
    assert_eq!(draw_row(&mut renderer, 6)?, large);
    renderer.upload((2, 2, [GREY; 4].as_flattened()))?;
    assert_eq!(
        draw_row(&mut renderer, 4)?,
        [BLACK, GREY, GREY, BLACK, RED, BLACK]
    );
    renderer.upload((1, 1, &RED))?;
    assert_eq!(
        draw_row(&mut renderer, 4)?,
        [BLACK, BLACK, BLACK, BLACK, RED, BLACK]
    );
    renderer.set_shader_passes(&[])?;
    assert_eq!(
        draw_row(&mut renderer, 4)?,
        [BLACK, RED, RED, RED, RED, BLACK]
    );
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_pooled_frames_keep_only_the_current_lease_and_never_receive_uploads() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let mut renderer = Renderer::new(&adapter, wgpu::TextureFormat::Rgba8Unorm)?;
    renderer.set_shader_passes(&[SWAP])?;
    let textures = [RED, GREEN, BLUE, BLACK, GREY].map(|color| {
        let image = renderer.upload_image((1, 1), "Producer slot");
        image.write(&renderer.queue, &color);
        Arc::new(image.view.texture().clone())
    });
    let mut bindings = Vec::new();
    for round in 0..2 {
        for (index, color) in [BLUE, GREEN, RED, BLACK, GREY].into_iter().enumerate() {
            renderer.set_texture(Arc::clone(&textures[index]))?;
            assert_eq!(draw_row(&mut renderer, 1)?, [BLACK, color, BLACK]);
            for (slot, texture) in textures.iter().enumerate() {
                assert_eq!(
                    Arc::strong_count(texture),
                    if slot == index { 2 } else { 1 }
                );
            }
            let binding = &renderer.frame.as_ref().unwrap().image.binding;
            if round == 0 {
                bindings.push(binding.clone());
            } else {
                assert_eq!(binding, &bindings[index]);
            }
        }
    }
    let mut video = SoftwareVideo::default();
    renderer.update(&mut video)?;
    assert_eq!(Arc::strong_count(&textures[4]), 2);
    assert_eq!(draw_row(&mut renderer, 1)?, [BLACK, GREY, BLACK]);

    // Switch to a same-sized software upload, then display the original slot again.
    video.submit_frame(VideoFrame {
        data: &0x001f_u16.to_ne_bytes(),
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    renderer.update(&mut video)?;
    assert_eq!(draw_row(&mut renderer, 1)?, [BLACK, RED, BLACK]);
    assert_eq!(Arc::strong_count(&textures[4]), 1);
    renderer.set_texture(Arc::clone(&textures[4]))?;
    assert_eq!(draw_row(&mut renderer, 1)?, [BLACK, GREY, BLACK]);
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_bgra_leases_match_rgba_uploads_with_and_without_srgb() -> Result<()> {
    use wgpu::TextureFormat::*;
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    for (output, input) in [(Rgba8Unorm, Bgra8Unorm), (Rgba8UnormSrgb, Bgra8UnormSrgb)] {
        let mut renderer = Renderer::new(&adapter, output)?;
        let image = Image::new(
            &renderer.device,
            &renderer.image_layout,
            input,
            (1, 1),
            "BGRA slot",
            wgpu::TextureUsages::COPY_DST,
            &[],
        );
        image.write(&renderer.queue, &[0, 128, 255, 255]);
        renderer.set_texture(Arc::new(image.view.texture().clone()))?;
        assert_eq!(
            draw_row(&mut renderer, 1)?,
            [BLACK, [255, 128, 0, 255], BLACK]
        );
        renderer.set_shader_passes(&[SWAP])?;
        assert_eq!(
            draw_row(&mut renderer, 1)?,
            [BLACK, [0, 128, 255, 255], BLACK]
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_rejected_shaders_leave_the_active_chain_usable() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    // Common window format: RGBA intermediates, BGRA on the surface.
    let mut renderer = Renderer::new(&adapter, wgpu::TextureFormat::Bgra8Unorm)?;
    renderer.upload((1, 1, &RED))?;
    renderer.set_shader_passes(&[SWAP, INVERT])?;
    for wgsl in [
        "not WGSL",
        "@group(0) @binding(1) var<uniform> extra: vec4f;
         fn effect(uv: vec2f) -> vec4f { return extra; }",
    ] {
        let error = renderer
            .set_shader_passes(&[
                SWAP,
                ShaderPass {
                    size: PassSize::Viewport,
                    wgsl,
                },
            ])
            .unwrap_err();
        assert!(error.to_string().contains("shader pass 2"), "{error}");
    }
    assert!(renderer.set_shader_passes(&[INVERT, SWAP]).is_err());
    // Red -> blue -> yellow, read back as BGRA bytes.
    assert_eq!(
        draw_row(&mut renderer, 1)?,
        [BLACK, [0, 255, 255, 255], BLACK]
    );
    Ok(())
}

fn render_target(
    renderer: &Renderer,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    render_target_with_views(renderer, format, width, height, &[])
}

fn render_target_with_views(
    renderer: &Renderer,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    view_formats: &[wgpu::TextureFormat],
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
        view_formats,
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

fn rejected_coverage(adapter: &wgpu::Adapter) -> Result<Renderer> {
    // Valid WGSL, but the extra binding is absent from the coverage layout.
    Renderer::with_descriptor(
        adapter,
        wgpu::TextureFormat::Rgba8Unorm,
        &Default::default(),
        "@group(1) @binding(1) var<uniform> extra: vec4f;
         fn effect(uv: vec2f) -> vec4f { return extra; }",
    )
}

#[test]
fn coverage_fallback_does_not_hide_device_or_nearest_failures() -> Result<()> {
    let (_, adapter) = noop_gpu(wgpu::Limits {
        max_bind_groups: 1,
        ..Default::default()
    })?;
    assert!(rejected_coverage(&adapter).is_err());
    // The mandatory nearest shader cannot write its float output to a uint target.
    assert!(noop_renderer(wgpu::TextureFormat::Rgba8Uint).is_err());
    Ok(())
}

#[test]
fn rejected_coverage_keeps_the_renderer_usable() -> Result<()> {
    let mut renderer = rejected_coverage(&noop_adapter()?)?;
    assert!(renderer.coverage.is_none());
    renderer.upload((3, 1, [BLACK, RED, BLACK].as_flattened()))?;
    draw(&mut renderer, (5, 5))?;
    renderer.set_shader_passes(&[SWAP, INVERT])?;
    draw(&mut renderer, (7, 7))
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_rejected_coverage_uses_nearest_on_retained_redraws() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let mut renderer = rejected_coverage(&adapter)?;
    renderer.upload((3, 1, [BLACK, RED, BLACK].as_flattened()))?;
    let nearest = [BLACK, BLACK, BLACK, RED, BLACK, BLACK, BLACK];
    assert_eq!(draw_row(&mut renderer, 5)?, nearest);
    renderer.set_shader_passes(&[SWAP])?;
    assert_eq!(
        draw_row(&mut renderer, 5)?,
        [BLACK, BLACK, BLACK, BLUE, BLACK, BLACK, BLACK]
    );
    renderer.set_shader_passes(&[])?;
    assert_eq!(draw_row(&mut renderer, 5)?, nearest);
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_fractional_coverage_preserves_exact_axes_and_custom_passes() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&adapter, format)?;
    let pixels = [BLACK, RED, BLACK, GREEN, GREEN, GREEN];
    let geometry = Geometry {
        width: 3,
        height: 2,
        aspect_ratio: None,
    };
    let draw = |renderer: &mut Renderer, size: (u32, u32), scale| -> Result<Vec<[u8; 4]>> {
        let target = render_target(renderer, format, size.0, size.1);
        renderer.render(
            &target.create_view(&Default::default()),
            size,
            geometry,
            scale,
        )?;
        let buffer = readback(renderer, &target)?;
        let bytes = buffer.slice(..).get_mapped_range()?;
        Ok(bytes
            .chunks(STRIDE as usize)
            .flat_map(|row| row.as_chunks::<4>().0[..size.0 as usize].iter().copied())
            .collect())
    };
    for external in [false, true] {
        if external {
            let image = renderer.upload_image((3, 2), "Producer");
            image.write(&renderer.queue, pixels.as_flattened());
            renderer.set_texture(Arc::new(image.view.texture().clone()))?;
        } else {
            renderer.upload((3, 2, pixels.as_flattened()))?;
        }
        for turns in 0..4 {
            let rotation = crate::Rotation::new(turns);
            renderer.rotation = rotation;
            // On odd turns 6x8 is divisible by 3x2, but not the oriented
            // frame (2x3). The fractional axis must still be filtered.
            let size = rotation.size((8, 6));
            let result = draw(&mut renderer, size, Scale::Fullscreen)?;
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let i = rotation.source_index((8, 6), x, y);
                    let expected = if i >= 24 {
                        GREEN
                    } else {
                        [[0, 0, 85, 255, 255, 85, 0, 0][i % 8], 0, 0, 255]
                    };
                    let actual = result[(y * size.0 + x) as usize];
                    assert!(
                        actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
                        "{turns} ({x},{y}): {actual:?} != {expected:?}"
                    );
                }
            }
        }
        renderer.rotation = Default::default();
        // Center the full 9x6 frame before clipping, including the odd bottom row.
        let cropped = draw(&mut renderer, (7, 5), Scale::Cropped)?;
        assert_eq!(&cropped[..7], &[BLACK, BLACK, RED, RED, RED, BLACK, BLACK]);
        assert_eq!(&cropped[21..], &[GREEN; 14]);
        renderer.set_shader_passes(&[SWAP])?;
        let custom = draw(&mut renderer, (8, 4), Scale::Fullscreen)?;
        assert_eq!(
            &custom[..8],
            &[BLACK, BLACK, BLACK, BLUE, BLUE, BLACK, BLACK, BLACK]
        );
        renderer.set_shader_passes(&[])?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn gpu_rotation_matches_upload_and_texture_on_repeated_draws() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&adapter, format)?;
    let geometry = Geometry {
        width: 3,
        height: 2,
        aspect_ratio: None,
    };
    let pixels = [1, 2, 3, 4, 5, 6].map(|r| [r, 0, 0, 255]);
    let mut video = SoftwareVideo::default();
    for external in [false, true] {
        if external {
            let image = renderer.upload_image((3, 2), "Rotating producer");
            image.write(&renderer.queue, pixels.as_flattened());
            renderer.set_texture(Arc::new(image.view.texture().clone()))?;
        } else {
            renderer.upload((3, 2, pixels.as_flattened()))?;
        }
        let nearest = ShaderPass {
            size: PassSize::Viewport,
            wgsl: shader::NEAREST,
        };
        for chain in [&[][..], &[nearest, nearest][..]] {
            renderer.set_shader_passes(chain)?;
            for (turns, expected) in [
                [1, 2, 3, 4, 5, 6],
                [3, 6, 2, 5, 1, 4],
                [6, 5, 4, 3, 2, 1],
                [4, 1, 5, 2, 6, 3],
            ]
            .into_iter()
            .enumerate()
            {
                assert!(video.set_rotation(turns as u32));
                renderer.update(&mut video)?;
                let size = video.rotation().size((3, 2));
                let target = render_target(&renderer, format, size.0, size.1);
                renderer.render(
                    &target.create_view(&Default::default()),
                    size,
                    geometry,
                    Scale::Fit,
                )?;
                let buffer = readback(&renderer, &target)?;
                let bytes = buffer.slice(..).get_mapped_range()?;
                for (row, expected) in bytes
                    .chunks(STRIDE as usize)
                    .zip(expected.chunks(size.0 as usize))
                {
                    for (&pixel, &red) in row.as_chunks::<4>().0.iter().zip(expected) {
                        assert_eq!(pixel, [red, 0, 0, 255], "{external} {turns}");
                    }
                }
            }
        }
    }
    Ok(())
}
