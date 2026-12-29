use super::*;

fn request() -> retro_hw_render_callback {
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut req: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    req.context_reset = Some(reset);
    req.context_type = RETRO_HW_CONTEXT_OPENGLES_VERSION;
    req
}

#[test]
fn dedicated_tags_ignore_version_fields_but_explicit_versions_must_be_known() {
    let mut req = request();
    for version in [
        GlesVersion::Es20,
        GlesVersion::Es30,
        GlesVersion::Es31,
        GlesVersion::Es32,
    ] {
        let (major, minor) = version.numbers();
        req.version_major = major.into();
        req.version_minor = minor.into();
        assert_eq!(minimum(&req).unwrap(), version);
    }
    req.version_minor = 3;
    assert!(minimum(&req).is_err());
    req.context_type = RETRO_HW_CONTEXT_OPENGLES2;
    assert_eq!(minimum(&req).unwrap(), GlesVersion::Es20);
    req.context_type = RETRO_HW_CONTEXT_OPENGLES3;
    assert_eq!(minimum(&req).unwrap(), GlesVersion::Es30);
}

#[test]
fn legacy_egl_can_offer_es3_without_minor_attributes_or_es3_configs() {
    for unavailable in [Ok(None), Err(egl::Error::BadAttribute)] {
        let config = pbuffer_config(3, |bit| match bit {
            egl::OPENGL_ES3_BIT => unavailable,
            egl::OPENGL_ES2_BIT => Ok(Some(7)),
            _ => unreachable!(),
        });
        assert_eq!(config.unwrap(), 7);
    }
    let mut attempts = Vec::new();
    let context = worker_context(3, 2, |attrs| {
        attempts.push(attrs.to_vec());
        if attrs == [egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE] {
            Ok(42)
        } else {
            Err(egl::Error::BadAttribute)
        }
    });
    assert_eq!(context, Ok(42));
    assert_eq!(
        attempts[0],
        [
            egl::CONTEXT_MAJOR_VERSION,
            3,
            egl::CONTEXT_MINOR_VERSION,
            2,
            egl::NONE
        ]
    );
    assert_eq!(attempts.len(), 2);
}

#[test]
fn offscreen_gles_rejects_desktop_gl_and_vulkan() {
    use retroflux_libretro_sys::{RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_HW_CONTEXT_VULKAN};

    for tag in [RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_HW_CONTEXT_VULKAN] {
        let mut req = request();
        req.context_type = tag;
        let mut slot = None;
        // SAFETY: The callback descriptor is initialized and writable.
        let accepted = unsafe {
            super::super::negotiate(
                &mut slot,
                HardwareApi::OffscreenGles,
                false,
                (&raw mut req).cast(),
                #[cfg(feature = "gpu")]
                &mut None,
            )
        };
        assert!(!accepted);
        assert!(slot.is_none());
        assert!(req.get_proc_address.is_none());
        assert!(req.get_current_framebuffer.is_none());
    }
}

fn first_preference_with_current_worker(api: HardwareApi) {
    use crate::loader::{Directories, environment::Environment};
    use retroflux_libretro_sys::{
        RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER, RETRO_ENVIRONMENT_SET_HW_RENDER,
    };

    let mut env = Environment::new(
        Directories {
            system: ".".into(),
            save: ".".into(),
        },
        Default::default(),
    )
    .unwrap();
    env.api = api;
    let expected = preference(env.api, false);
    assert_ne!(expected.0, retroflux_libretro_sys::RETRO_HW_CONTEXT_NONE);
    env.loading = true;
    let mut req = request();
    req.context_type = RETRO_HW_CONTEXT_OPENGLES2;
    // SAFETY: The request and output live through their respective callbacks.
    unsafe {
        assert!(env.command(
            None,
            true,
            RETRO_ENVIRONMENT_SET_HW_RENDER,
            (&raw mut req).cast()
        ));
        let _worker = env.hardware.as_ref().unwrap().bind().unwrap();
        let mut tag = 0u32;
        let flexible = env.command(
            None,
            true,
            RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER,
            (&raw mut tag).cast(),
        );
        assert_eq!((tag, flexible), expected);
    }
}

#[test]
#[ignore = "requires headless EGL with GLES texture sharing"]
fn shared_frames_pin_their_slots_and_capture_only_on_request() {
    use crate::OffscreenVideo;
    use retroflux_core::graphics::{Graphics, GraphicsError, Renderer, Renderers, SessionId};
    use retroflux_core::{VideoFrame, VideoSink};

    struct Pattern;
    impl Renderer<GlesContext, f32> for Pattern {
        const REQUIREMENTS: GlesRequirements = GlesRequirements::new(GlesVersion::Es20);
        fn create(_: &GlesContext) -> Result<Self, GraphicsError> {
            Ok(Self)
        }
        fn render(
            &mut self,
            frame: retroflux_graphics::gles::GlesFrame<'_>,
            red: &f32,
        ) -> Result<(), GraphicsError> {
            let gl = frame.gl();
            // SAFETY: Current context, frame covers the 3x2 test rectangle.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, frame.framebuffer());
                gl.clear_color(*red, 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(0, 1, 3, 1);
                gl.clear_color(0., 1., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.disable(glow::SCISSOR_TEST);
            }
            Ok(())
        }
    }
    struct Leases(Vec<GlesFrame>);
    impl VideoSink for Leases {
        fn submit_external(&mut self, resource: &dyn std::any::Any) -> bool {
            self.0
                .push(resource.downcast_ref::<GlesFrame>().unwrap().clone());
            true
        }
        fn submit_frame(&mut self, _: VideoFrame<'_>) {
            panic!("unexpected display readback");
        }
    }

    // Model the display with a second pbuffer on this thread. Leave it
    // unbound while the worker runs, but keep its share group alive.
    let req = Pattern::REQUIREMENTS;
    let (display, context) = create(HardwareApi::Auto, req.version, descriptor(req)).unwrap();
    let output = {
        let _current = display.bind().unwrap();
        let gl = context.gl();
        // SAFETY: Finish initializing five distinct textures before sharing.
        // The display outlives every worker and lease below.
        unsafe {
            let textures = std::array::from_fn(|_| {
                let texture = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                texture.0
            });
            gl.finish();
            GlesOutput::current(textures).unwrap()
        }
    };
    first_preference_with_current_worker(HardwareApi::SharedGles(output));
    let mut host = OffscreenVideo::with_api(Leases(Vec::new()), HardwareApi::SharedGles(output));
    let video = Renderers::new().with::<GlesContext, Pattern>().video();
    let size = (3, 2);
    host.prepare(SessionId::new(), video, size)
        .unwrap()
        .unwrap();
    for red in [1f32, 0., 0., 0., 0.] {
        host.render(&red, size, false).unwrap();
        host.finish().unwrap();
    }
    assert_eq!(host.gles_captures(), 0);
    host.render(&0f32, size, false).unwrap();
    assert!(host.finish().is_err());
    let first = host.inner().0[0].clone();
    check_window_pixels(&display, &context, &first);
    assert_eq!(
        host.capture_gles(&first).unwrap(),
        [[0, 255, 0, 255].repeat(3), [255, 0, 0, 255].repeat(3)].concat()
    );
    let mut foreign = first.clone();
    foreign.texture = Arc::new(*first.texture);
    assert!(host.capture_gles(&foreign).is_err());
    assert_eq!(host.gles_captures(), 1);
    assert_eq!(host.readbacks(), 0);
}

/// Sample a frame as a window does, relying only on the frame's own fence.
fn check_window_pixels(display: &Gl, context: &GlesContext, frame: &GlesFrame) {
    let fenced = EGL
        .as_ref()
        .is_ok_and(|egl| GlesFences::new(egl, display.display).is_some());
    assert_eq!(frame.ready.is_some(), fenced);
    assert!(frame.wait());
    assert!(frame.wait(), "a repeated or paused frame waits again");
    let _current = display.bind().unwrap();
    let gl = context.gl();
    let mut pixels = [0; 24];
    // SAFETY: The window's context is current and the lease pins the texture.
    unsafe {
        let framebuffer = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(glow::NativeTexture(*frame.texture)),
            0,
        );
        gl.read_pixels(
            0,
            0,
            3,
            2,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut pixels)),
        );
        gl.delete_framebuffer(framebuffer);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    let rows = [[255, 0, 0, 255].repeat(3), [0, 255, 0, 255].repeat(3)].concat();
    assert_eq!(pixels, *rows);
}

#[test]
#[ignore = "requires headless GLES"]
fn gles_readback_preserves_state_and_orients_the_active_rectangle() {
    check_readback(HardwareApi::Auto);
}

#[test]
#[ignore = "requires EGL with GLES 2 and pbuffers"]
fn offscreen_gles_probes_with_a_current_worker_and_reads_pixels() {
    first_preference_with_current_worker(HardwareApi::OffscreenGles);
    check_readback(HardwareApi::OffscreenGles);
}

fn check_readback(api: HardwareApi) {
    for bottom_left in [false, true] {
        let mut req = request();
        req.context_type = RETRO_HW_CONTEXT_OPENGLES2;
        req.bottom_left_origin = bottom_left;
        let mut owner = negotiate(api, req).unwrap();
        assert!(!owner.gles.as_ref().unwrap().shared());
        let _ = owner.prepare(5, 4).unwrap();
        let hw = Hardware::Gl(Box::new(owner));
        let _current = hw.bind().unwrap();
        let Hardware::Gl(owner) = &hw else {
            unreachable!()
        };
        let target = owner.target.as_ref().unwrap();
        let gl = &target.gl;
        let es3 = gl.version().major >= 3;
        // SAFETY: Target and pack state belong to the current test context.
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            for (row, red) in [0., 1.].into_iter().enumerate() {
                gl.scissor(0, row as i32, 3, 1);
                gl.clear_color(red, 0.4, 0.2, 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 8);
            let buffer = es3.then(|| {
                gl.read_buffer(glow::NONE);
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                gl.pixel_store_i32(glow::PACK_ROW_LENGTH, 10);
                gl.pixel_store_i32(glow::PACK_SKIP_ROWS, 1);
                let buffer = gl.create_buffer().unwrap();
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(buffer));
                buffer
            });
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            let mut pixels = vec![];
            hw.read(3, 2, &mut pixels).unwrap();
            for (index, word) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let expected = if (index < 3) == bottom_left {
                    0xffff6633
                } else {
                    0xff006633
                };
                assert_eq!(u32::from_ne_bytes(*word), expected);
            }
            assert_eq!(gl.get_parameter_i32(glow::PACK_ALIGNMENT), 8);
            if let Some(buffer) = buffer {
                assert_eq!(gl.get_parameter_i32(glow::PACK_ROW_LENGTH), 10);
                assert_eq!(gl.get_parameter_i32(glow::PACK_SKIP_ROWS), 1);
                assert_eq!(
                    gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING),
                    Some(buffer)
                );
                assert_eq!(
                    gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                    None
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
                assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), glow::NONE as i32);
                gl.delete_buffer(buffer);
            }
        }
    }
}
