use super::*;

#[test]
fn missing_renderer_is_not_evidence_of_software_gl() {
    assert!(super::check_renderer(None).is_ok());
    assert!(super::check_renderer(Some(c"unknown")).is_ok());
    assert!(super::check_renderer(Some(c"llvmpipe")).is_err());
    assert!(super::check_renderer(Some(c"Apple Software Renderer")).is_err());
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
pub(in crate::loader) fn suspended_wayland_frame(window: crate::NativeWindow) {
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_reset = Some(reset);
    window.suspended.set(true);
    #[cfg(feature = "gles")]
    {
        request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
        // Probing on a Wayland-only driver must leave the real surface available.
        assert_eq!(
            gles::without_headless_gl(false, request, Some(&window)),
            RETRO_HW_CONTEXT_OPENGL_CORE
        );
    }
    let mut core = native::create(request, &window).unwrap();
    let _ = core.prepare(3, 2).unwrap();
    let _current = core.bind().unwrap();
    let gl = &core.target.as_ref().unwrap().gl;
    // SAFETY: The prepared core framebuffer is bound in the current context.
    unsafe {
        gl.clear_color(1., 0., 0., 1.);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
    core.present_native((3, 2)).unwrap();
    core.redraw_native().unwrap();
    assert_eq!(window.take_feedback().draws, 0);
    let frame = core.capture_native().unwrap().unwrap();
    assert_eq!(frame, (3, 2, [255, 0, 0, 255].repeat(6)));
    window.suspended.set(false);
    window.update(
        retroflux_video::Scale::Fit,
        crate::NativeComposition {
            effects: ["invalid WGSL".to_owned()].into(),
            overlay: None,
        },
    );
    core.redraw_native().unwrap();
    let activity = window.take_feedback();
    assert_eq!(activity.draws, 1);
    assert!(activity.effect_unavailable);
    assert!(window.composition().effects.is_empty());
    core.redraw_native().unwrap();
    assert!(!window.take_feedback().effect_unavailable);
    assert_eq!(core.capture_native().unwrap().unwrap(), frame);
    core.invalidate_native();
    core.redraw_native().unwrap();
    assert_eq!(window.take_feedback().draws, 1);
    assert!(core.capture_native().unwrap().is_none());
    core.present_native((3, 2)).unwrap();
    assert_eq!(core.capture_native().unwrap().unwrap(), frame);
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
fn readback_is_tightly_packed_and_restores_core_state() {
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(3, 3).unwrap();
    let _current = core.bind().unwrap();
    let target = core.target.as_ref().unwrap();
    let gl = &target.gl;
    let apple = gl.supported_extensions().contains("GL_APPLE_row_bytes");
    let mesa = gl.supported_extensions().contains("GL_MESA_pack_invert");
    let mut pixels = [0xcc; 96]; // Include slack for the deliberately padded core stride.
    target.read(3, 3, &mut pixels, false).unwrap();
    assert_eq!(pixels[..36], [0; 36]);
    // SAFETY: The core's context is current and all objects live through readback.
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        for (row, red) in [0.0, 0.5, 1.0].into_iter().enumerate() {
            gl.scissor(0, row as i32, 3, 1);
            gl.clear_color(red, 1.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        gl.read_buffer(glow::NONE);
        let other = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(other));
        let buffer = gl.create_buffer().unwrap();
        gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(buffer));
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 8);
        gl.pixel_store_i32(glow::PACK_ROW_LENGTH, 6);
        if apple {
            gl.pixel_store_i32(PACK_ROW_BYTES_APPLE, 32);
        }
        if mesa {
            gl.pixel_store_i32(PACK_INVERT_MESA, 1);
        }
        assert_eq!(gl.get_error(), glow::NO_ERROR);
        target.read(3, 3, &mut pixels, false).unwrap();
        assert_eq!(
            gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
            Some(other)
        );
        assert_eq!(
            gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING),
            Some(buffer)
        );
        assert_eq!(gl.get_parameter_i32(glow::PACK_ALIGNMENT), 8);
        assert_eq!(gl.get_parameter_i32(glow::PACK_ROW_LENGTH), 6);
        if apple {
            assert_eq!(gl.get_parameter_i32(PACK_ROW_BYTES_APPLE), 32);
        }
        if mesa {
            assert_eq!(gl.get_parameter_i32(PACK_INVERT_MESA), 1);
        }
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
        assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), glow::NONE as i32);
        gl.delete_buffer(buffer);
        gl.delete_framebuffer(other);
    }
    assert_eq!(&pixels[36..], &[0xcc; 60]);
    for (row, red) in pixels[..36].as_chunks::<12>().0.iter().zip([0, 128, 255]) {
        assert_eq!(
            row.as_slice(),
            u32::from_be_bytes([255, red, 255, 0])
                .to_ne_bytes()
                .repeat(3)
        );
    }
}

#[cfg(all(target_os = "macos", feature = "gpu"))]
#[test]
#[ignore = "requires CGL and Metal on the same GPU"]
fn metal_preserves_gl_connection_across_invalid_context() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    let output =
        retroflux_gpu::Output::new(device, queue, wgpu::TextureFormat::Rgba8Unorm).unwrap();
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(2, 2).unwrap();
    let mut hardware = Hardware::Gl(Box::new(core));
    hardware.connect(output).unwrap();
    let _current = hardware.bind().unwrap();
    let first = hardware.render(2, 2).unwrap().unwrap();
    {
        let other = Gl::create(request).unwrap();
        let _foreign = other.bind().unwrap();
        assert_eq!(
            hardware.render(2, 2).err().as_deref(),
            Some("invalid GL context")
        );
    }
    let next = hardware
        .render(2, 2)
        .unwrap()
        .expect("Metal still connected");
    assert_eq!(next.pixels().unwrap(), first.pixels().unwrap());
}

#[cfg(all(target_os = "macos", feature = "gpu"))]
#[test]
#[ignore = "requires CGL and Metal on the same GPU"]
fn metal_preserves_gl_state_and_retained_rows_across_flips() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    let output =
        retroflux_gpu::Output::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    unsafe extern "C" fn reset() {}
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(3, 2).unwrap();
    let _current = core.bind().unwrap();
    let target = core.target.as_ref().unwrap();
    let gl = &target.gl;
    let mut transfer = metal::Transfer::new(output);
    // SAFETY: The context is bound and owns the target and temporary names.
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        for (row, red) in [0.0, 1.0].into_iter().enumerate() {
            gl.scissor(0, row as i32, 3, 1);
            gl.clear_color(red, 0.5, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        gl.enable(glow::FRAMEBUFFER_SRGB);
        gl.read_buffer(glow::NONE);
        let other = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(other));
        let first = transfer.render(target, 3, 2, false).unwrap();
        let flipped = transfer.render(target, 3, 2, true).unwrap();
        assert!(gl.is_enabled(glow::SCISSOR_TEST));
        assert!(gl.is_enabled(glow::FRAMEBUFFER_SRGB));
        assert_eq!(
            gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
            Some(other)
        );
        assert_eq!(
            gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
            Some(target.framebuffer)
        );
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
        assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), glow::NONE as i32);
        gl.delete_framebuffer(other);
        transfer.clear(target);
        for (frame, reds) in [(first, [0, 255]), (flipped, [255, 0])] {
            let pixels = frame.pixels().unwrap();
            for (row, red) in pixels.as_chunks::<12>().0.iter().zip(reds) {
                assert_eq!(row.as_slice(), [red, 128, 0, 255].repeat(3));
            }
        }
    }
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
fn count_only_refresh_skips_pixels_but_probes_and_pixel_sinks_still_read() {
    use crate::loader::{Directories, environment::Environment};
    use retroflux_core::{
        AudioSink, AvInfo, AvSink, Control, Host, InputSource, StereoSample, VideoFrame, VideoSink,
    };

    #[derive(Default)]
    struct Sink {
        count_only: bool,
        notifications: usize,
        images: usize,
    }
    impl VideoSink for Sink {
        fn accepts_without_pixels(&self) -> bool {
            self.count_only
        }
        fn submit_without_pixels(&mut self) {
            self.notifications += 1;
        }
        fn submit_frame(&mut self, frame: VideoFrame<'_>) {
            assert_eq!(frame.data.len(), 16);
            self.images += 1;
        }
    }
    impl AudioSink for Sink {
        fn write_samples(&mut self, _: &[StereoSample]) -> usize {
            unreachable!()
        }
    }
    impl AvSink for Sink {
        fn configure(&mut self, _: AvInfo) -> bool {
            unreachable!()
        }
    }
    impl InputSource for Sink {
        fn poll(&mut self) {
            unreachable!()
        }
        fn state(&self, _: u32, _: Control) -> i16 {
            unreachable!()
        }
    }

    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(2, 2).unwrap();
    let mut env = Environment::new(
        Directories {
            system: ".".into(),
            save: ".".into(),
        },
        Default::default(),
    )
    .unwrap();
    env.hardware = Some(Hardware::Gl(Box::new(core)));
    env.av = Some(retro_system_av_info {
        geometry: retro_game_geometry {
            base_width: 2,
            base_height: 2,
            max_width: 2,
            max_height: 2,
            aspect_ratio: 1.0,
        },
        timing: retro_system_timing {
            fps: 60.0,
            sample_rate: 48000.0,
        },
    });
    for (width, count_only, report) in [
        (0, true, false),
        (2, true, false),
        (2, true, true),
        (2, false, false),
    ] {
        let mut video = Sink {
            count_only,
            ..Default::default()
        };
        let mut host = Host {
            video: &mut video,
            input: &mut Sink::default(),
            audio: &mut Sink::default(),
            av: &mut Sink::default(),
        };
        env.report = report.then(Default::default);
        env.video_scratch.clear();
        // SAFETY: Hardware refresh sentinel with a prepared, current target.
        let result = callbacks::run(&mut env, Some(&mut host), || unsafe {
            callbacks::video(std::ptr::without_provenance(usize::MAX), width, 2, 0);
        });
        if width == 0 {
            assert!(result.is_err());
            assert!(!env.has_video);
            assert_eq!((video.notifications, video.images), (0, 0));
            continue;
        }
        result.unwrap();
        let skipped = count_only && !report;
        assert!(env.has_video);
        assert_eq!(env.video_scratch.is_empty(), skipped);
        assert_eq!(video.notifications, usize::from(skipped));
        assert_eq!(video.images, usize::from(!skipped));
    }
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
fn context_loss_stops_readback_and_revokes_teardown() {
    use std::cell::Cell;

    thread_local! {
        static ERROR: Cell<u32> = const { Cell::new(glow::NO_ERROR) };
    }
    extern "system" fn get_error() -> u32 {
        ERROR.take()
    }
    unsafe extern "C" fn callback() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
    request.context_reset = Some(callback);
    request.context_destroy = Some(callback);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(1, 1).unwrap();
    let current = core.bind().unwrap();
    // SAFETY: Use the current driver's dispatch except for the matching
    // glGetError ABI. Inject a single loss report, not a wedged driver.
    let gl = unsafe {
        glow::Context::from_loader_function_cstr(|name| {
            if name == c"glGetError" {
                get_error as *const _
            } else {
                core.proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const _)
            }
        })
    };
    core.target.as_mut().unwrap().gl = gl;
    let hw = Hardware::Gl(Box::new(core));
    assert!(hw.destroy_callback().is_some());
    let mut pixels = Vec::new();
    ERROR.set(glow::INVALID_ENUM);
    hw.read(1, 1, &mut pixels).unwrap();
    hw.finish_without_pixels(1, 1).unwrap();
    assert!(hw.finish_without_pixels(2, 1).is_err());
    ERROR.set(glow::CONTEXT_LOST);
    assert!(hw.read(1, 1, &mut pixels).is_err());
    assert!(hw.finish_without_pixels(1, 1).is_err());
    // A fallback transfer in the same callback must not retry the lost target.
    assert!(hw.read(1, 1, &mut pixels).is_err());
    drop(current);
    assert!(hw.bind().is_err());
    assert!(hw.destroy_callback().is_none());
}

#[test]
#[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
fn gl_negotiation_commits_only_the_first_success_during_load() {
    use crate::loader::{Directories, environment::Environment};

    unsafe extern "C" fn callback() {}
    let set = |env: &mut Environment, request: &mut retro_hw_render_callback| {
        // SAFETY: The descriptor is initialized and writable for this command.
        unsafe {
            env.command(
                None,
                false,
                RETRO_ENVIRONMENT_SET_HW_RENDER,
                std::ptr::from_mut(request).cast(),
            )
        }
    };
    for api in [HardwareApi::Auto, HardwareApi::GlCore] {
        let mut env = Environment::new(
            Directories {
                system: ".".into(),
                save: ".".into(),
            },
            Default::default(),
        )
        .unwrap();
        env.api = api;
        // SAFETY: Only integers, bools and optional callbacks.
        let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
        request.context_reset = Some(callback);
        request.context_destroy = Some(callback);
        request.cache_context = true;
        request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
        assert!(!set(&mut env, &mut request));
        env.loading = true;
        request.context_type = RETRO_HW_CONTEXT_OPENGL;
        assert!(!set(&mut env, &mut request));
        assert!(request.get_current_framebuffer.is_none() && request.get_proc_address.is_none());
        assert!(env.hardware.is_none());
        request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
        let mut replacement = request;
        replacement.context_destroy = None;
        assert!(set(&mut env, &mut request));
        assert!(request.get_current_framebuffer.is_some() && request.get_proc_address.is_some());
        assert!(!set(&mut env, &mut replacement));
        assert!(
            replacement.get_current_framebuffer.is_none() && replacement.get_proc_address.is_none()
        );
        env.loading = false;
        let hw = env.hardware.as_mut().unwrap();
        assert!(hw.destroy_callback().is_none());
        let reset = hw.prepare(2, 2, env.negotiation).unwrap();
        assert!(hw.prepare(2, 2, env.negotiation).is_err());
        let _current = hw.bind().unwrap();
        // SAFETY: The test callback has no arguments and its context is current.
        unsafe { reset() };
        assert_ne!(hw.framebuffer(), 0);
        assert!(hw.destroy_callback().is_some());
        let Hardware::Gl(core) = hw else {
            panic!("expected GL")
        };
        let gl = &core.target.as_ref().unwrap().gl;
        // SAFETY: Both hosts request desktop GL >= 3.3, current above.
        let profile = unsafe { gl.get_parameter_i32(glow::CONTEXT_PROFILE_MASK) };
        assert_ne!(profile as u32 & glow::CONTEXT_CORE_PROFILE_BIT, 0);
    }
}
