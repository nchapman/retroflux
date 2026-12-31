//! Exercise the native player with a slow display. Snapshots are requested
//! only at the end; frame delivery must stay GPU-resident up to that point.
#![cfg(all(
    feature = "sdk-graphics",
    any(target_os = "linux", target_os = "macos")
))]

use std::time::Instant;

use retroflux_core::{AudioSink, StereoSample, graphics::Api};
use retroflux_libretro::{HardwareApi, OffscreenVideo};
use retroflux_player::Player;
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, NativeSession};
use retroflux_test_host::ScriptedInput;

struct Silent;
impl AudioSink for Silent {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

#[test]
#[ignore = "requires desktop GL, Vulkan and GPU sharing on the same adapter"]
fn player_publishes_gpu_frames_and_retains_unfiltered_pixels() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    for api in [HardwareApi::GlCore, HardwareApi::Vulkan] {
        check_player(
            api,
            (
                device.clone(),
                queue.clone(),
                wgpu::TextureFormat::Rgba8UnormSrgb,
            ),
            cfg!(target_os = "linux"),
            |_| {},
        );
        for extension in ["slangp", "glslp"] {
            check_scanlines(&instance, api, extension);
        }
    }
}

fn check_player(
    api: HardwareApi,
    context: (wgpu::Device, wgpu::Queue, wgpu::TextureFormat),
    required: bool,
    inspect: impl FnOnce(&mut retroflux_video::FrameReceiver),
) {
    let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
    let (player, mut frames) = Player::new(Instant::now());
    let mut player = player.map_video(|publisher| OffscreenVideo::with_api(publisher, api));
    player
        .video_sink_mut()
        .connect_gpu(context, required)
        .unwrap();
    assert!(player.configure(session.av_info()));
    let mut input = ScriptedInput::default();
    let mut audio = Silent;
    for i in 0..18 {
        let tick = player
            .tick(
                player.deadline().unwrap(),
                &mut session,
                &mut audio,
                &mut input,
            )
            .unwrap();
        assert!(tick.published);
        if i % 5 == 0 {
            assert!(frames.latest().is_some());
        }
    }
    assert_eq!(player.video_sink_mut().readbacks(), 0);
    assert!(matches!(
        (api, player.video_sink_mut().backend()),
        (HardwareApi::Vulkan, Some(Api::Vulkan(_))) | (HardwareApi::GlCore, Some(Api::Gl(_)))
    ));
    inspect(&mut frames);
    let ((width, height, pixels), _) = player.video().snapshot().unwrap();
    assert_eq!((width, height), (16, 8));
    assert_eq!(pixels.len(), 16 * 8 * 4);
    for (i, &pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(pixel, [0, if i % 16 == 1 { 255 } else { 0 }, 0, 255]);
    }
}

fn check_scanlines(instance: &wgpu::Instance, api: HardwareApi, extension: &str) {
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    // 4x Pulse: one aligned RGBA row, and scanlines must alternate within
    // each source row rather than being magnified along with the bar.
    let size = (64, 32);
    let (mut presenter, target) =
        retroflux_video::Presenter::offscreen(&adapter, wgpu::TextureFormat::Rgba8Unorm, size)
            .unwrap();
    let preset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/shaders/scanlines.slangp")
        .with_extension(extension);
    presenter.set_shader_preset(&preset).unwrap();
    check_player(api, presenter.gpu_context(), true, |frames| {
        let (video, geometry) = frames.latest().unwrap();
        assert!(
            video.clone().take_texture().is_some(),
            "{api:?}: expected GPU frame"
        );
        assert!(presenter.draw(size, video, geometry, || {}).unwrap());
    });

    let (device, queue, _) = presenter.gpu_context();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Shader viewport capture"),
        size: u64::from(size.0 * size.1 * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(size.0 * 4),
                ..Default::default()
            },
        },
        target.size(),
    );
    let submission = queue.submit([encoder.finish()]).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    rx.try_recv().unwrap().unwrap();
    let pixels = buffer.slice(..).get_mapped_range().unwrap();
    for (i, &pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % size.0 as usize, i / size.0 as usize);
        let green = if x / 4 != 1 {
            0
        } else if y.is_multiple_of(2) {
            255
        } else {
            128
        };
        assert_eq!(pixel, [0, green, 0, 255], "{api:?} at ({x}, {y})");
    }
}
