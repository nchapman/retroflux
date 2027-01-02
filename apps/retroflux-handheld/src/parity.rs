mod bench;
mod hardware;

use glow::HasContext;
use retroflux_frontend::{Presentation, ui};
use retroflux_ui::{Frame, ListState, Renderer, Ui, Viewport, column, image};

const WIDTH: u32 = crate::Device::Brick.size().0;
const HEIGHT: u32 = crate::Device::Brick.size().1;
const STRIDE: u32 = WIDTH * 4;
const BYTES: usize = (STRIDE * HEIGHT) as usize;

#[test]
#[ignore = "requires a 1024x768 GLES 2 display and a wgpu adapter"]
fn gles_matches_wgpu_and_composites_frame_uploads() {
    let mut ui = ui::new();
    let viewport = Viewport::new(WIDTH, HEIGHT, 480.0, 1.0).unwrap();
    use retroflux_ui::clean::{Header, Icon, Row, Screen, Style, Trailing};
    let mut menu = Screen::new(&mut ui, viewport, Style::Pause);
    menu.header(Header {
        title: "Pulse",
        context: "Paused",
        icon: Icon::Controller,
        status: "12:00",
        battery: None,
        charging: false,
    });
    let actions = [
        ("Resume", Icon::Play),
        ("Save state", Icon::Save),
        ("Load state", Icon::Load),
    ];
    menu.list(&mut ListState::new(1), actions.len(), |i| {
        let (label, icon) = actions[i];
        Row::new(label, ()).icon(icon).trailing(Trailing::Chevron)
    });
    let mut frame = menu.finish();
    // Clip both ends of a translucent thumbnail beside the Clean menu.
    let pixels = [
        255, 128, 0, 255, 0, 192, 255, 128, 96, 0, 255, 255, 0, 0, 0, 0,
    ];
    // Force two atlas pages with artwork drawn over the menu. Return to
    // the first page for the last card to check paint order across bindings.
    let mut art = ui.canvas(viewport);
    let tile = retroflux_ui::Rect {
        x: 460.,
        y: 120.,
        width: 100.,
        height: 100.,
    };
    art.set_clip(Some(retroflux_ui::Rect {
        y: 135.,
        height: 70.,
        ..tile
    }));
    art.image(tile, 2, 2, pixels.into());
    art.set_clip(None);
    let cards: Vec<std::sync::Arc<[u8]>> = (0..5)
        .map(|i| [30 * i, 180, 255, 128].repeat(512 * 384).into())
        .collect();
    for (i, pixels) in cards.iter().chain(cards.first()).enumerate() {
        art.image(
            retroflux_ui::Rect {
                x: 30. + 75. * i as f32,
                y: 330.,
                width: 120.,
                height: 90.,
            },
            512,
            384,
            pixels.clone(),
        );
    }
    frame.overlay(art.finish());
    let expected = wgpu_pixels(&mut ui, &frame);

    let mut screen = crate::display::Screen::new(crate::Device::Brick, false).unwrap();
    screen
        .draw_ui((WIDTH, HEIGHT), &mut ui, &frame, None, || {})
        .unwrap();
    let gl = screen.context();
    let mut actual = vec![0; BYTES];
    let read = |out: &mut [u8]| {
        assert_eq!(out.len(), BYTES);
        #[allow(unsafe_code)]
        // SAFETY: Screen keeps its context current until swap. The buffer holds
        // HEIGHT complete RGBA8 rows, each aligned to GL's default pack size.
        unsafe {
            gl.read_pixels(
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(out)),
            );
            assert_eq!(gl.get_error(), glow::NO_ERROR);
        }
    };
    screen
        .draw_ui((WIDTH, HEIGHT), &mut ui, &frame, None, || read(&mut actual))
        .unwrap();

    // GL returns the bottom scanline first.
    let rows = actual.as_chunks::<{ STRIDE as usize }>().0.iter().rev();
    for (y, (gles, wgpu)) in rows
        .zip(expected.as_chunks::<{ STRIDE as usize }>().0.iter())
        .enumerate()
    {
        for (x, (a, b)) in gles
            .as_chunks::<4>()
            .0
            .iter()
            .zip(wgpu.as_chunks::<4>().0)
            .enumerate()
        {
            // Independent UNORM blend implementations (e.g. llvmpipe and
            // Vulkan) can round a partially covered pixel in opposite directions.
            assert!(
                a.iter().zip(b).all(|(&a, &b)| a.abs_diff(b) <= 1),
                "GLES vs wgpu at ({x}, {y}): {a:?} vs {b:?}"
            );
        }
    }
    check_video(&mut screen, read);
    check_fractional_rows(&mut screen, read);
    check_error_origin(&mut screen, &mut ui, &frame);
    check_ui_limits(&mut screen, &mut ui, viewport);
}

// At 3:2 scale every third output center falls on a source row boundary.
// The center row must contain equal contributions from both source rows.
fn check_fractional_rows(screen: &mut crate::display::Screen, read: impl Fn(&mut [u8])) {
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
    let (mut sender, mut frames) = retroflux_video::frame_channel();
    let rows: Vec<_> = (0..480)
        .map(|i| if i % 2 == 0 { 0xff0000u32 } else { 0 })
        .collect();
    sender.submit_frame(VideoFrame {
        data: bytemuck::cast_slice(&rows),
        width: 1,
        height: 480,
        pitch: 4,
        format: PixelFormat::Xrgb8888,
    });
    sender
        .publish(Geometry {
            width: 1,
            height: 480,
            aspect_ratio: Some(WIDTH as f32 / 720.0),
        })
        .unwrap();
    let mut pixels = vec![0; BYTES];
    screen
        .draw_latest((WIDTH, HEIGHT), &mut frames, || read(&mut pixels))
        .unwrap();
    for y in 0..720 {
        let index = ((HEIGHT - 1 - 24 - y) * WIDTH + WIDTH / 2) * 4;
        let expected = [255, 128, 0][y as usize % 3];
        assert!(
            pixels[index as usize].abs_diff(expected) <= 1,
            "output row {y}"
        );
    }
}

fn check_ui_limits(screen: &mut crate::display::Screen, ui: &mut Ui, viewport: Viewport) {
    // Shared allocations deduplicate. Use unique images to require a fifth page.
    let images = column((0..17).map(|i| {
        image::<()>(512, 512, vec![i; 512 * 512 * 4].into())
            .width(8.)
            .height(8.)
    }));
    let frame = ui.layout(viewport, images);
    let err = screen
        .draw_ui((WIDTH, HEIGHT), ui, &frame, None, || {})
        .unwrap_err();
    assert!(err.to_string().contains("atlas budget"));
}

fn check_error_origin(screen: &mut crate::display::Screen, ui: &mut Ui, frame: &Frame<()>) {
    let gl = screen.context();
    #[allow(unsafe_code)]
    // SAFETY: The context is current. This unsupported capability causes
    // GL_INVALID_ENUM without modifying the framebuffer or touching memory.
    unsafe {
        gl.enable(glow::TEXTURE_2D);
    }
    let err = screen
        .draw_ui((WIDTH, HEIGHT), ui, frame, None, || {})
        .unwrap_err();
    assert!(err.to_string().contains("before UI draw"), "{err}");
    screen
        .draw_ui((WIDTH, HEIGHT), ui, frame, None, || {})
        .unwrap();
}

#[test]
#[ignore = "requires a hardware Vulkan presentation queue; run handheld:vulkan"]
fn vulkan_composes_and_presents_retained_video() {
    let dir = tempfile::tempdir().unwrap();
    let device = crate::Device::Brick;
    let storage = crate::Storage::local(crate::Profile::Brick, dir.path()).unwrap();
    let mut app = storage.application([]).unwrap();
    let mut screen = crate::vulkan::open(device, false, &mut app).unwrap();
    let (gpu, queue, texture) = screen.composed_frame();
    // Inject only the WSI result. The next frame must rebuild the actual
    // SDL surface and swapchain on the original device and texture.
    screen.lose_surface();
    assert!(screen.take_retry());
    check_video(&mut screen, |out| {
        // Compare the exact source of the swapchain copy with the GLES
        // assertions below, including GL's bottom-first row order.
        let mut pixels = read_texture(&gpu, &queue, &texture);
        if texture.format() == wgpu::TextureFormat::Bgra8Unorm {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        for (dst, src) in out
            .as_chunks_mut::<{ STRIDE as usize }>()
            .0
            .iter_mut()
            .zip(pixels.rchunks_exact(STRIDE as usize))
        {
            dst.copy_from_slice(src);
        }
    });
}

fn check_video<P: Presentation>(screen: &mut P, read: impl Fn(&mut [u8])) {
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
    let (mut sender, mut frames) = retroflux_video::frame_channel();
    let rows = [0xf800u16, 0x001f];
    sender.submit_frame(VideoFrame {
        data: bytemuck::cast_slice(&rows),
        width: 1,
        height: 2,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    sender
        .publish(Geometry {
            width: 1,
            height: 2,
            aspect_ratio: None,
        })
        .unwrap();
    let mut pixels = vec![0; BYTES];
    let draw = |screen: &mut P, frames: &mut _, pixels: &mut [u8]| {
        assert!(
            screen
                .draw_latest((WIDTH, HEIGHT), frames, || read(pixels))
                .unwrap()
        );
    };
    draw(screen, &mut frames, &mut pixels);
    // Bottom-left origin. A centered 1:2 image starts at column 320.
    let pixel = |x: usize, y: usize| 4 * (y * WIDTH as usize + x);
    assert_eq!(
        &pixels[pixel(319, 50)..pixel(321, 50)],
        &[0, 0, 0, 255, 0, 0, 255, 255]
    );
    assert_eq!(&pixels[pixel(320, 600)..pixel(321, 600)], &[255, 0, 0, 255]);

    // No new publication: reuse the last image and composite a Clean toast.
    let plain = pixels.clone();
    use retroflux_ui::clean::{Icon, Screen, Style};
    let mut ui = ui::new();
    let viewport = Viewport::new(WIDTH, HEIGHT, 480., 1.).unwrap();
    let mut toast = Screen::<()>::new(&mut ui, viewport, Style::Overlay);
    toast.toast("Saved", Icon::Check);
    let toast = toast.finish();
    screen
        .draw_overlay((WIDTH, HEIGHT), &mut ui, &toast, &mut frames, || {
            read(&mut pixels)
        })
        .unwrap();
    assert_eq!(&pixels[pixel(512, 600)..][..4], &[255, 0, 0, 255]);
    let toast_area = pixel(805, 695)..pixel(965, 695);
    assert!(
        pixels[toast_area.clone()]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[1] > 150)
    );
    // Drawing the retained frame without the toast must restore every pixel.
    draw(screen, &mut frames, &mut pixels);
    assert!(pixels == plain);

    // A subsequent external core must start with the default scale.
    screen.set_scale(retroflux_video::Scale::Integer);
    screen.clear_frame();
    draw(screen, &mut frames, &mut pixels);
    assert!(
        pixels[toast_area]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == [0, 0, 0, 255])
    );
    assert_eq!(pixels[pixel(512, 600)], 255);

    // Five rows leave black bars at integer scale, but fill the height at Fit.
    sender.submit_frame(VideoFrame {
        data: bytemuck::cast_slice(&[0xf800u16; 5]),
        width: 1,
        height: 5,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    sender
        .publish(Geometry {
            width: 1,
            height: 5,
            aspect_ratio: None,
        })
        .unwrap();
    draw(screen, &mut frames, &mut pixels);
    assert_eq!(pixels[pixel(512, 0)], 255);

    // A timeline invalidation must actually swap black, without crediting
    // the cleared image as another game frame.
    sender.invalidate();
    let mut swapped = false;
    assert!(
        !screen
            .draw_latest((WIDTH, HEIGHT), &mut frames, || {
                swapped = true;
                read(&mut pixels);
            })
            .unwrap()
    );
    assert!(swapped);
    assert_eq!(&pixels[pixel(512, 0)..][..4], &[0, 0, 0, 255]);
    assert!(frames.timing().is_none());

    // A later notification can cover the cleared timeline before the next
    // game frame. Dismissing it must also swap black, not leave a stale UI.
    screen
        .draw_overlay((WIDTH, HEIGHT), &mut ui, &toast, &mut frames, || {})
        .unwrap();
    pixels.fill(255);
    assert!(
        !screen
            .draw_latest((WIDTH, HEIGHT), &mut frames, || read(&mut pixels))
            .unwrap()
    );
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&pixel| pixel == [0, 0, 0, 255])
    );
}

fn wgpu_pixels(ui: &mut Ui, frame: &Frame<()>) -> Vec<u8> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = Renderer::new(&device, format);
    renderer.prepare(&device, &queue, ui, frame).unwrap();
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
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
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    renderer.draw(&mut pass);
    drop(pass);
    queue.submit([encoder.finish()]).unwrap();
    read_texture(&device, &queue, &output)
}

fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, output: &wgpu::Texture) -> Vec<u8> {
    let mut encoder = device.create_command_encoder(&Default::default());
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: BYTES as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(STRIDE),
                ..Default::default()
            },
        },
        output.size(),
    );
    let submission_index = queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    buffer.slice(..).get_mapped_range().unwrap().to_vec()
}
