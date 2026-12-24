//! Exercise the native player with a slow display. Snapshots are requested
//! only at the end; frame delivery must stay GPU-resident up to that point.
#![cfg(all(feature = "sdk-graphics", target_os = "linux"))]

use std::time::Instant;

use retroflux_audio::AudioRecorder;
use retroflux_input::ScriptedInput;
use retroflux_libretro::{HardwareApi, OffscreenVideo};
use retroflux_player::Player;
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, NativeSession};

#[test]
#[ignore = "requires desktop GL and Vulkan external FD interop"]
fn player_publishes_gpu_frames_and_retains_unfiltered_pixels() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    for api in [HardwareApi::GlCore, HardwareApi::Vulkan] {
        let mut session = NativeSession::<Pulse>::load(Content::None).unwrap();
        let (player, mut frames) = Player::new(Instant::now());
        let mut player = player.map_video(|publisher| OffscreenVideo::with_api(publisher, api));
        player
            .video_sink_mut()
            .connect_gpu(
                (
                    device.clone(),
                    queue.clone(),
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ),
                true,
            )
            .unwrap();
        assert!(player.configure(session.av_info()));
        let mut input = ScriptedInput::default();
        let mut audio = AudioRecorder::default();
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
        assert!(player.video_sink_mut().backend().is_some());
        let ((width, height, pixels), _) = player.video().snapshot().unwrap();
        assert_eq!((width, height), (16, 8));
        assert_eq!(pixels.len(), 16 * 8 * 4);
        for (i, &pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(pixel, [0, if i % 16 == 1 { 255 } else { 0 }, 0, 255]);
        }
    }
}
