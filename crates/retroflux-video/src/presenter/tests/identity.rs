use super::*;
use wgpu::TextureFormat::Rgba8Unorm;

const PIXEL: VideoFrame<'static> = VideoFrame {
    data: &[255; 4],
    width: 1,
    height: 1,
    pitch: 4,
    format: PixelFormat::Xrgb8888,
};

#[test]
fn direct_clones_share_an_image_but_not_future_submissions() -> Result<()> {
    let mut renderer = noop_renderer(Rgba8Unorm)?;
    let mut video = SoftwareVideo::default();
    video.submit_frame(PIXEL);
    let mut copy = video.clone();
    renderer.update(&mut video)?;
    draw(&mut renderer, (2, 2))?;
    renderer.update(&mut copy)?;
    assert!(!renderer.frame.as_ref().unwrap().fresh);
    assert!(copy.take_upload()?.is_none());
    for source in [&mut video, &mut copy] {
        source.submit_frame(PIXEL);
        renderer.update(source)?;
        assert!(renderer.frame.as_ref().unwrap().fresh);
        draw(&mut renderer, (2, 2))?;
    }
    Ok(())
}

#[test]
fn metadata_republication_is_not_a_new_software_or_gpu_image() -> Result<()> {
    let mut renderer = noop_renderer(Rgba8Unorm)?;
    let image = renderer.upload_image((1, 1), "recycled slot");
    let texture = Arc::new(image.view.texture().clone());
    for hardware in [true, false] {
        let (mut tx, mut rx) = crate::frame_channel();
        for turns in [1, 0] {
            if hardware {
                assert!(tx.submit_external(&texture));
            } else {
                tx.submit_frame(PIXEL);
            }
            assert!(tx.publish(SQUARE)?);
            renderer.update(rx.latest().unwrap().0)?;
            assert!(renderer.frame.as_ref().unwrap().fresh);
            draw(&mut renderer, (2, 2))?;
            assert!(tx.repeat_frame());
            assert!(tx.set_rotation(turns));
            assert!(tx.publish(SQUARE)?);
            let (video, _) = rx.latest().unwrap();
            renderer.update(video)?;
            assert_eq!(renderer.rotation.turns(), turns);
            assert!(!renderer.frame.as_ref().unwrap().fresh);
            assert!(video.take_texture().is_none());
            assert!(video.take_upload()?.is_none());
            assert!(tx.publish(Geometry {
                aspect_ratio: Some(2.0),
                ..SQUARE
            })?);
            renderer.update(rx.latest().unwrap().0)?;
            assert!(!renderer.frame.as_ref().unwrap().fresh);
        }
    }
    Ok(())
}

#[cfg(feature = "slang")]
#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn superseded_and_visible_clears_reset_paused_composite_history() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let size = (2, 2);
    let (mut presenter, target) = Presenter::offscreen(&adapter, Rgba8Unorm, size)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.slang");
    std::fs::write(
        &path,
        r#"#version 450
layout(std140,set=0,binding=0) uniform UBO { mat4 MVP; } global;
#pragma stage vertex
layout(location=0) in vec4 Position;
layout(location=1) in vec2 TexCoord;
layout(location=0) out vec2 uv;
void main(){ gl_Position=global.MVP*Position; uv=TexCoord; }
#pragma stage fragment
layout(location=0) in vec2 uv;
layout(location=0) out vec4 color;
layout(push_constant) uniform Push { uint FrameCount; } params;
layout(set=0,binding=2) uniform sampler2D OriginalHistory1;
void main(){ color=vec4(texture(OriginalHistory1,uv).r,float(params.FrameCount),0.,1.); }
"#,
    )?;
    presenter.set_shader_preset(&path)?;
    let (mut tx, mut rx) = crate::frame_channel();
    let sample = |presenter: &mut Presenter, rx: &mut crate::FrameReceiver| -> Result<[u8; 4]> {
        assert!(presenter.draw_composite(size, rx.latest(), |_, _, _, _| Ok(()), || {})?);
        let buffer = readback(&presenter.renderer, &target)?;
        Ok(buffer.slice(..).get_mapped_range()?[..4].try_into()?)
    };
    for visible in [false, true] {
        tx.submit_frame(PIXEL);
        tx.publish(SQUARE)?;
        assert!(presenter.draw_latest(size, &mut rx, || {})?);
        tx.invalidate();
        if visible {
            assert!(!presenter.draw_latest(size, &mut rx, || {})?);
        }
        tx.submit_frame(PIXEL);
        tx.publish(SQUARE)?;
        assert_eq!(sample(&mut presenter, &mut rx)?, BLACK);
        assert!(tx.set_rotation(if visible { 0 } else { 1 }));
        assert!(tx.publish(SQUARE)?);
        assert_eq!(sample(&mut presenter, &mut rx)?, BLACK);
        tx.submit_frame(PIXEL);
        tx.publish(SQUARE)?;
        assert_eq!(sample(&mut presenter, &mut rx)?, [255, 255, 0, 255]);
    }
    Ok(())
}
