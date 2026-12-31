//! Exercise wgpu validation, resource lifetimes and submissions without a
//! surface. Noop stores no texels; pixel assertions belong in the device tests.
use super::*;
use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};

#[test]
fn fixed_target_reuses_video_for_paused_composition_and_checks_size() -> Result<()> {
    let adapter = noop_adapter()?;
    let size = (8, 6);
    assert!(Presenter::offscreen(&adapter, Bgra8Unorm, (0, 6)).is_err());
    assert!(Presenter::offscreen(&adapter, Bgra8UnormSrgb, size).is_err());
    let (mut presenter, target) = Presenter::offscreen(&adapter, Bgra8Unorm, size)?;
    assert_eq!((target.width(), target.height()), size);
    assert!(target.usage().contains(wgpu::TextureUsages::COPY_SRC));
    let (mut publisher, mut frames) = crate::frame_channel();
    assert!(!presenter.draw_latest(size, &mut frames, || panic!())?);
    publisher.submit_frame(VideoFrame {
        data: &[0, 0],
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    assert!(publisher.publish(SQUARE)?);
    assert!(
        presenter
            .draw_latest((6, 8), &mut frames, || panic!())
            .is_err()
    );
    let mut count = 0;
    assert!(presenter.draw_latest(size, &mut frames, || count += 1)?);
    presenter.set_shader_passes(&[SWAP, INVERT])?;
    assert!(presenter.draw_composite(
        size,
        frames.latest(),
        |_, _, format, _| {
            assert_eq!(format, target.format());
            Ok(())
        },
        || count += 1
    )?);
    assert_eq!(count, 2);
    presenter.clear_frame();
    assert!(presenter.draw_custom(size, |_, _, _, _| Ok(()), || count += 1)?);
    assert_eq!(count, 3);
    Ok(())
}

#[test]
fn paused_software_frame_uploads_once_per_empty_renderer() -> Result<()> {
    let (mut publisher, mut frames) = crate::frame_channel();
    publisher.submit_frame(VideoFrame {
        data: &[255; 12],
        width: 3,
        height: 2,
        pitch: 6,
        format: PixelFormat::Rgb565,
    });
    assert!(publisher.publish(SQUARE)?);
    let mut first = noop_renderer(Bgra8Unorm)?;
    first.update(frames.latest().unwrap().0)?;
    draw(&mut first, (8, 6))?;
    drop(first);
    assert!(frames.latest().unwrap().0.take_upload()?.is_none());

    let mut renderer = noop_renderer(Bgra8Unorm)?;
    for _ in 0..2 {
        renderer.update(frames.latest().unwrap().0)?;
        let frame = renderer.frame.as_ref().expect("restore paused frame");
        assert_eq!(frame.image.size(), (3, 2));
        assert!(frame.fresh);
        draw(&mut renderer, (8, 6))?;
        renderer.update(frames.latest().unwrap().0)?;
        assert!(!renderer.frame.as_ref().unwrap().fresh);
        renderer.frame = None;
    }
    renderer.update(&mut SoftwareVideo::default())?;
    assert!(renderer.frame.is_none());
    Ok(())
}

#[test]
fn software_uploads_reuse_the_binding_until_the_frame_size_changes() -> Result<()> {
    let mut renderer = noop_renderer(Bgra8UnormSrgb)?;
    assert_eq!(renderer.source_format, Rgba8UnormSrgb);
    let mut video = SoftwareVideo::default();
    let padded = VideoFrame {
        data: &[0; 14],
        width: 3,
        height: 2,
        pitch: 8,
        format: PixelFormat::Rgb565,
    };
    video.submit_frame(padded);
    renderer.update(&mut video)?;
    assert!(video.take_upload()?.is_none());
    let frame = renderer.frame.as_ref().unwrap();
    assert!(frame.fresh);
    assert_eq!(frame.image.size(), (3, 2));
    assert_eq!(frame.image.view.texture().format(), Rgba8UnormSrgb);
    let binding = frame.image.binding.clone();
    draw(&mut renderer, (8, 6))?;
    assert!(video.repeat_frame());
    renderer.update(&mut video)?;
    assert!(!renderer.frame.as_ref().unwrap().fresh);
    video.submit_frame(VideoFrame {
        data: &[255; 14],
        ..padded
    });
    renderer.update(&mut video)?;
    let frame = renderer.frame.as_ref().unwrap();
    assert!(frame.fresh);
    assert_eq!(frame.image.binding, binding);
    renderer.upload((1, 1, &GREEN))?;
    let image = &renderer.frame.as_ref().unwrap().image;
    assert_eq!(image.size(), (1, 1));
    assert_ne!(image.binding, binding);
    draw(&mut renderer, (8, 6))
}

#[test]
fn rejected_inputs_preserve_the_last_presentable_frame() -> Result<()> {
    let mut renderer = noop_renderer(Bgra8Unorm)?;
    assert_eq!(renderer.source_format, Rgba8Unorm);
    renderer.upload((1, 1, &RED))?;
    let binding = renderer.frame.as_ref().unwrap().image.binding.clone();
    let limit = renderer.device.limits().max_texture_dimension_2d;
    renderer.check_size((limit, limit))?;
    let width = limit + 1;
    let error = renderer
        .upload((width, 1, &vec![0; width as usize * 4]))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{width}x1 exceeds GPU dimension limit {limit}")
    );
    let mut video = SoftwareVideo::default();
    video.submit_frame(VideoFrame {
        data: &[],
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    assert_eq!(
        renderer.update(&mut video).unwrap_err().to_string(),
        "invalid video frame pitch or length"
    );
    let target = render_target(&renderer, Bgra8Unorm, 4, 4);
    let view = target.create_view(&Default::default());
    let invalid = Geometry { width: 0, ..SQUARE };
    let error = renderer
        .render(&view, (4, 4), invalid, Scale::Integer)
        .unwrap_err();
    assert_eq!(error.to_string(), "invalid viewport");
    let frame = renderer.frame.as_ref().unwrap();
    assert!(frame.fresh);
    assert_eq!(frame.image.binding, binding);
    renderer.render(&view, (4, 4), SQUARE, Scale::Integer)?;
    assert!(!renderer.frame.as_ref().unwrap().fresh);
    Ok(())
}

fn surface_config() -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format: Bgra8Unorm,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width: 4,
        height: 4,
        desired_maximum_frame_latency: 2,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
    }
}

#[test]
fn ui_views_follow_device_capabilities_without_changing_video_format() {
    use ui::Target as Ui;
    use wgpu::DownlevelFlags as Flags;
    let mut config = surface_config();
    assert!(matches!(
        Ui::configure(&mut config, Flags::all()),
        Ui::Native
    ));
    config.format = Bgra8UnormSrgb;
    assert!(matches!(
        Ui::configure(&mut config, Flags::empty()),
        Ui::Native
    ));
    assert!(matches!(
        Ui::configure(&mut config, Flags::VIEW_FORMATS),
        Ui::Staged(None)
    ));
    assert!(config.view_formats.is_empty());
    assert!(matches!(
        Ui::configure(&mut config, Flags::all()),
        Ui::SurfaceView
    ));
    assert_eq!(config.view_formats, [Bgra8Unorm]);
    assert_eq!(config.format, Bgra8UnormSrgb);
}

#[test]
fn failed_ui_allocation_does_not_render_present_or_poison_the_cache() -> Result<()> {
    let renderer = noop_renderer(Rgba8UnormSrgb)?;
    let mut presenter = Presenter {
        target: Target::Texture(render_target(&renderer, Rgba8UnormSrgb, 4, 4)),
        ui: ui::Target::Staged(None),
        renderer,
        scale: Scale::Fit,
    };
    // Force real bind group validation: integer images cannot supply float texels.
    presenter.renderer.output_format = wgpu::TextureFormat::Rgba8Uint;
    let error = presenter
        .draw_ui(
            (4, 4),
            None,
            |_, _, _, _| panic!("render"),
            || panic!("present"),
        )
        .unwrap_err();
    assert!(error.to_string().contains("UI composition"), "{error}");
    assert!(matches!(presenter.ui, ui::Target::Staged(None)));
    presenter.renderer.output_format = Rgba8UnormSrgb;
    assert!(presenter.draw_ui((4, 4), None, |_, _, _, _| Ok(()), || {})?);
    Ok(())
}

#[test]
fn failed_surface_rebuild_stops_before_acquiring_or_consuming_a_frame() -> Result<()> {
    let renderer = noop_renderer(Bgra8Unorm)?;
    let (mut tx, mut rx) = crate::frame_channel();
    tx.submit_frame(VideoFrame {
        data: &0x00112233_u32.to_ne_bytes(),
        width: 1,
        height: 1,
        pitch: 4,
        format: PixelFormat::Xrgb8888,
    });
    tx.publish(SQUARE)?;
    let mut config = surface_config();
    for (work, size) in [(Rebuild::None, (8, 8)), (Rebuild::Surface, (4, 4))] {
        let result = select_latest(&mut rx, || {
            acquire_image(
                &renderer,
                &mut config,
                size,
                work,
                |next| {
                    assert_eq!((next.width, next.height), size);
                    // Noop has no window surfaces. Trigger real device validation.
                    let _ = render_target(&renderer, Bgra8Unorm, 0, 4);
                },
                || panic!("must not acquire after a failed configuration"),
            )
            .map(Some)
            .map_err(|(failure, message)| {
                assert_eq!(failure, Failure::Fatal);
                message.into()
            })
        });
        let Err(error) = result else {
            panic!("expected a configuration error")
        };
        assert!(
            error.to_string().contains("surface configuration"),
            "{error}"
        );
        assert_eq!((config.width, config.height), (4, 4));
    }
    let (_, video, _) = select_latest(&mut rx, || Ok(Some(())))?.unwrap();
    assert_eq!(
        video.unwrap().take_upload()?.unwrap().2,
        [0x11, 0x22, 0x33, 255]
    );
    Ok(())
}

#[test]
fn failed_submission_does_not_mark_the_frame_displayed() -> Result<()> {
    let mut renderer = noop_renderer(Bgra8Unorm)?;
    renderer.upload((1, 1, &BLUE))?;
    let target = render_target(&renderer, Bgra8Unorm, 4, 4);
    let view = target.create_view(&Default::default());
    target.destroy();
    let scope = renderer
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let error = renderer
        .render(&view, (4, 4), SQUARE, Scale::Fit)
        .unwrap_err();
    let validation = pollster::block_on(scope.pop()).unwrap();
    assert!(validation.to_string().contains("destroyed"), "{validation}");
    assert_eq!(error.to_string(), "GPU submission failed");
    assert!(renderer.frame.as_ref().unwrap().fresh);
    draw(&mut renderer, (4, 4))?;
    assert!(!renderer.frame.as_ref().unwrap().fresh);
    Ok(())
}

#[test]
fn notifications_coalesce_before_upload_and_persist_across_resizes() -> Result<()> {
    let mut renderer = noop_renderer(Bgra8Unorm)?;
    renderer.set_notification(Some("obsolete"));
    let message = format!(
        "{:★<80}",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 .,:!-_+/%()"
    );
    renderer.set_notification(Some(&format!("{message}ignored")));
    assert_eq!(renderer.pending_notification.as_ref(), Some(&message));
    assert!(renderer.notification.is_none());
    draw(&mut renderer, (1, 1))?;
    assert!(renderer.frame.is_none());
    assert!(renderer.pending_notification.is_none());
    let overlay = renderer.notification.as_ref().unwrap();
    assert_eq!(overlay.size(), (483, 11));
    let binding = overlay.binding.clone();
    renderer.upload((1, 1, &RED))?;
    draw(&mut renderer, (640, 480))?;
    assert_eq!(renderer.notification.as_ref().unwrap().binding, binding);
    renderer.set_notification(Some(""));
    assert!(renderer.notification.is_none());
    renderer.set_notification(Some("cancelled"));
    renderer.set_notification(None);
    draw(&mut renderer, (8, 6))?;
    assert!(renderer.notification.is_none());
    Ok(())
}

#[test]
fn rotating_textures_reuse_bindings_but_only_the_current_slot_is_leased() -> Result<()> {
    let mut renderer = noop_renderer(Bgra8Unorm)?;
    let slots: Vec<_> = (0..6)
        .map(|_| {
            let image = renderer.upload_image((1, 1), "Producer slot");
            Arc::new(image.view.texture().clone())
        })
        .collect();
    for texture in &slots[..5] {
        renderer.set_texture(Arc::clone(texture))?;
    }
    let cached = renderer.texture_cache[1].binding.clone();
    renderer.set_texture(Arc::clone(&slots[1]))?;
    assert_eq!(renderer.frame.as_ref().unwrap().image.binding, cached);
    draw(&mut renderer, (4, 4))?;
    renderer.set_texture(Arc::clone(&slots[5]))?;
    assert_eq!(renderer.texture_cache.len(), 5);
    for (image, texture) in renderer.texture_cache.iter().zip(&slots[1..]) {
        assert_eq!(image.view.texture(), texture.as_ref());
    }
    assert!(
        slots[..5]
            .iter()
            .all(|texture| Arc::strong_count(texture) == 1)
    );
    assert_eq!(Arc::strong_count(&slots[5]), 2);
    // Even a same-size upload needs private storage, not a producer's slot.
    renderer.upload((1, 1, &RED))?;
    assert_eq!(Arc::strong_count(&slots[5]), 1);
    let frame = renderer.frame.as_ref().unwrap();
    assert!(frame.lease.is_none());
    assert_ne!(frame.image.view.texture(), slots[5].as_ref());
    draw(&mut renderer, (4, 4))
}

#[test]
fn incompatible_producer_textures_never_enter_the_cache() -> Result<()> {
    use wgpu::{
        TextureDimension::{D1, D2},
        TextureUsages as Usage,
    };
    let mut renderer = noop_renderer(Bgra8Unorm)?;
    let sampled = Usage::TEXTURE_BINDING;
    for (format, usage, dimension, layers, samples) in [
        (Rgba8UnormSrgb, sampled, D2, 1, 1),
        (Rgba8Unorm, Usage::COPY_DST, D2, 1, 1),
        (Rgba8Unorm, sampled, D1, 1, 1),
        (Rgba8Unorm, sampled, D2, 2, 1),
        (Rgba8Unorm, sampled | Usage::RENDER_ATTACHMENT, D2, 1, 4),
    ] {
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Incompatible producer slot"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let error = renderer.set_texture(Arc::new(texture)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "expected a sampleable 2D GPU frame in the presenter format"
        );
        assert!(renderer.texture_cache.is_empty());
        assert!(renderer.frame.is_none());
    }
    Ok(())
}

#[test]
fn offscreen_checks_compositor_and_target_limits_before_allocation() -> Result<()> {
    let (_, adapter) = noop_gpu(wgpu::Limits {
        max_bind_groups: 1,
        ..Default::default()
    })?;
    let error = Presenter::offscreen(&adapter, Rgba8Unorm, (4, 4))
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "adapter below minimum compositor limits");

    let adapter = noop_adapter()?;
    let limit = adapter.limits().max_texture_dimension_2d;
    let height = limit + 1;
    let error = Presenter::offscreen(&adapter, Rgba8Unorm, (1, height))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!("1x{height} exceeds GPU dimension limit {limit}")
    );
    Ok(())
}

#[test]
fn custom_draw_uses_the_host_target_and_only_presents_after_success() -> Result<()> {
    let size = (8, 6);
    let (mut presenter, target) = Presenter::offscreen(&noop_adapter()?, Bgra8Unorm, size)?;
    let (device, queue, source) = presenter.gpu_context();
    assert_eq!(source, Rgba8Unorm);
    assert!(!presenter.draw_custom((8, 0), |_, _, _, _| panic!(), || panic!())?);
    let error = presenter
        .draw_custom(size, |_, _, _, _| Err("overlay failed".into()), || panic!())
        .unwrap_err();
    assert_eq!(error.to_string(), "overlay failed");

    let events = std::cell::RefCell::new(Vec::new());
    assert!(presenter.draw_custom(
        size,
        |gpu, submissions, format, view| {
            assert_eq!(gpu, &device);
            assert_eq!(submissions, &queue);
            assert_eq!(format, Bgra8Unorm);
            assert_eq!(view.texture(), &target);
            let mut encoder = device.create_command_encoder(&Default::default());
            drop(render_pass(&mut encoder, view));
            assert!(queue.submit([encoder.finish()]).is_some());
            events.borrow_mut().push("submitted");
            Ok(())
        },
        || events.borrow_mut().push("pre_present")
    )?);
    assert_eq!(events.into_inner(), ["submitted", "pre_present"]);
    Ok(())
}

#[test]
fn invalidation_waits_for_a_drawable_then_presents_only_the_overlay() -> Result<()> {
    let size = (8, 6);
    let (mut presenter, _) = Presenter::offscreen(&noop_adapter()?, Rgba8Unorm, size)?;
    let (mut tx, mut rx) = crate::frame_channel();
    tx.submit_frame(VideoFrame {
        data: &[0; 2],
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    });
    assert!(tx.publish_sampled(SQUARE, std::time::Instant::now())?);
    assert!(presenter.draw_latest(size, &mut rx, || {})?);
    tx.invalidate();
    presenter.set_notification(Some("reset"));
    assert!(!presenter.draw_latest((0, 6), &mut rx, || panic!())?);
    assert_eq!(rx.timing().unwrap().sequence, 1);
    assert!(presenter.renderer.frame.is_some());
    assert!(presenter.renderer.notification.is_none());

    let mut presented = false;
    assert!(!presenter.draw_latest(size, &mut rx, || presented = true)?);
    assert!(presented);
    assert!(rx.timing().is_none());
    assert!(presenter.renderer.frame.is_none());
    assert!(presenter.renderer.notification.is_some());
    Ok(())
}

#[test]
fn resize_commits_before_timeout_and_retries_without_reconfiguring() -> Result<()> {
    let renderer = noop_renderer(Bgra8Unorm)?;
    let mut config = surface_config();
    let size = (8, 6);
    let mut configurations = 0;
    for work in [Rebuild::None, Rebuild::None, Rebuild::Chain] {
        let (failure, _) = acquire_image(
            &renderer,
            &mut config,
            size,
            work,
            |next| {
                assert_eq!((next.width, next.height), size);
                configurations += 1;
            },
            || CurrentSurfaceTexture::Timeout,
        )
        .unwrap_err();
        assert_eq!(failure, Failure::Busy);
        assert_eq!((config.width, config.height), size);
        assert_eq!(configurations, if work == Rebuild::Chain { 2 } else { 1 });
    }
    let oversized = (1, renderer.device.limits().max_texture_dimension_2d + 1);
    let (failure, _) = acquire_image(
        &renderer,
        &mut config,
        oversized,
        Rebuild::None,
        |_| panic!(),
        || panic!(),
    )
    .unwrap_err();
    assert_eq!(failure, Failure::Fatal);
    assert_eq!((config.width, config.height), size);
    Ok(())
}

#[test]
fn lost_device_takes_priority_over_pending_surface_replacement() -> Result<()> {
    let (instance, adapter) = noop_gpu(Default::default())?;
    let renderer = Renderer::new(&adapter, Bgra8Unorm)?;
    let mut recovery = Recovery::default();
    assert!(
        !recovery
            .presented(Err(Failure::Lost), |failure| *failure)
            .unwrap()
    );
    let window = Window {
        surface: None,
        config: surface_config(),
        instance,
        adapter,
        source: None,
        lost: Default::default(),
        recovery,
    };
    let lost = window.lost.clone();
    let mut presenter = Presenter {
        target: Target::Window(Box::new(window)),
        ui: ui::Target::Native,
        renderer,
        scale: Scale::Fit,
    };
    let draw = |presenter: &mut Presenter| {
        presenter
            .draw_custom((4, 4), |_, _, _, _| panic!(), || panic!())
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        draw(&mut presenter),
        "cannot recreate this GPU window surface"
    );
    lost.set("disconnected".into()).unwrap();
    assert_eq!(draw(&mut presenter), "GPU device lost: disconnected");
    Ok(())
}
