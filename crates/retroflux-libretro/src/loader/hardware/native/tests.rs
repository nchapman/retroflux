use std::sync::Arc;

use glow::HasContext;

use super::*;
use crate::loader::native::{NativeComposition, NativeOverlay};

const SIZE: Size = (4, 7);
const VIEWPORT: Rect = (1, 1, 2, 4);

fn pbuffer(test: impl FnOnce(&Target, &mut Compositor, egl::Surface)) {
    sized_pbuffer((3, 3), SIZE, test);
}

fn sized_pbuffer(
    source: Size,
    size: Size,
    test: impl FnOnce(&Target, &mut Compositor, egl::Surface),
) {
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(source.0, source.1).unwrap();
    // A single-buffer pbuffer exercises framebuffer zero without a compositor.
    let (egl, display) = (core.egl, core.display);
    let id = egl
        .query_context(display, core.context, egl::CONFIG_ID)
        .unwrap();
    let config = egl
        .choose_first_config(display, &[egl::CONFIG_ID, id, egl::NONE])
        .unwrap()
        .unwrap();
    let surface = egl
        .create_pbuffer_surface(
            display,
            config,
            &[
                egl::WIDTH,
                size.0 as i32,
                egl::HEIGHT,
                size.1 as i32,
                egl::NONE,
            ],
        )
        .unwrap();
    let mut compositor = Compositor::new(&core, config).unwrap();
    let current = core.bind().unwrap();
    egl.make_current(display, Some(surface), Some(surface), Some(core.context))
        .unwrap();
    test(core.target.as_ref().unwrap(), &mut compositor, surface);
    drop(current);
    egl.destroy_surface(display, surface).unwrap();
}

#[test]
#[ignore = "requires desktop EGL"]
fn native_blit_scales_flips_and_restores_core_state() {
    pbuffer(|target, compositor, surface| {
        let gl = &target.gl;
        // SAFETY: Our GL context and pbuffer remain current throughout the test.
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            for (y, red) in [(0, 1.), (1, 0.)] {
                gl.scissor(0, y, 1, 1);
                gl.clear_color(red, 0., 1. - red, 0.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.read_buffer(glow::NONE);
            let other = gl.create_framebuffer().unwrap();
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(other));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.disable(glow::SCISSOR_TEST);
            gl.draw_buffer(glow::FRONT);
            gl.clear_color(1., 1., 1., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::SCISSOR_TEST);
            gl.draw_buffers(&[glow::NONE, glow::FRONT_LEFT]);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target.framebuffer));
            gl.color_mask_draw_buffer(0, false, true, false, true);
            gl.enable(glow::FRAMEBUFFER_SRGB);
            gl.enable(glow::RASTERIZER_DISCARD);
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            for (bottom_left, turns) in [true, false]
                .into_iter()
                .flat_map(|flip| (0..4).map(move |t| (flip, t)))
            {
                gl.enable(u32::MAX); // stale error
                let frame = Frame {
                    size: (1, 2),
                    bottom_left,
                };
                compositor
                    .run(target, surface, Some(frame), |renderer| {
                        renderer.draw(
                            gl,
                            SIZE,
                            Some(VIEWPORT),
                            retroflux_video::Rotation::new(turns),
                            &NativeComposition::default(),
                        )?;
                        gl.finish(); // Test reads the pbuffer from the other context.
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(gl.get_error(), glow::INVALID_ENUM);
                assert_eq!(
                    gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                    Some(other)
                );
                assert_eq!(
                    gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                    Some(target.framebuffer)
                );
                assert!(gl.is_enabled(glow::SCISSOR_TEST));
                assert!(gl.is_enabled(glow::FRAMEBUFFER_SRGB));
                assert!(gl.is_enabled(glow::RASTERIZER_DISCARD));
                assert_eq!(
                    gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK),
                    [false, true, false, true]
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
                assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), glow::NONE as i32);
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                assert_eq!(gl.get_parameter_i32(glow::DRAW_BUFFER), glow::NONE as i32);
                assert_eq!(
                    gl.get_parameter_i32(glow::DRAW_BUFFER1),
                    glow::FRONT_LEFT as i32
                );
                gl.read_buffer(glow::FRONT);
                let mut pixels = [0; 4 * 7 * 4];
                gl.read_pixels(
                    0,
                    0,
                    4,
                    7,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels)),
                );
                assert_eq!(gl.get_error(), glow::NO_ERROR);
                for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (i % 4, i / 4);
                    let expected = if !(1..3).contains(&x) || !(2..6).contains(&y) {
                        [0, 0, 0]
                    } else if [y < 4, x == 2, y >= 4, x == 1][turns as usize] == bottom_left {
                        [255, 0, 0]
                    } else {
                        [0, 0, 255]
                    };
                    assert_eq!(pixel[..3], expected, "{x}, {y}");
                }
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(other));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target.framebuffer));
            }
            gl.delete_framebuffer(other);
        }
    });
}

fn pixel(gl: &glow::Context, x: i32, y: i32) -> [u8; 3] {
    pixel_at(gl, SIZE, x, y)
}

fn pixel_at(gl: &glow::Context, size: Size, x: i32, y: i32) -> [u8; 3] {
    let mut rgba = [0; 4];
    // SAFETY: Current private context has tight packing and no pack buffer.
    unsafe {
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        gl.read_buffer(glow::FRONT);
        gl.read_pixels(
            x,
            size.1 as i32 - 1 - y,
            1,
            1,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut rgba)),
        );
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    [rgba[0], rgba[1], rgba[2]]
}

#[test]
#[ignore = "requires desktop EGL"]
fn native_redraw_uses_retained_frame_and_composites_after_viewport_effects() {
    pbuffer(|target, compositor, surface| {
        let gl = &target.gl;
        let mut rgba = [128, 0, 0, 128].repeat(3 * 5);
        rgba[4..8].copy_from_slice(&[0, 0, 255, 255]);
        rgba[24..28].copy_from_slice(&[255, 255, 255, 255]);
        let composition = NativeComposition {
            effects: Arc::from([
                "fn effect(uv: vec2f) -> vec4f {
                    if any(textureDimensions(pixels) != vec2u(1, 2)) { return vec4f(1.); }
                    return nearest(uv).bgra;
                }"
                .into(),
                "fn effect(uv: vec2f) -> vec4f {
                    if any(textureDimensions(pixels) != vec2u(2, 4)) { return vec4f(1.); }
                    return nearest(uv).grba;
                }"
                .into(),
            ]),
            overlay: Some(Arc::new(NativeOverlay::new((2, 3, 3, 5), rgba).unwrap())),
        };
        compositor
            .run(target, surface, None, |renderer| {
                assert!(renderer.capture(gl)?.is_none());
                renderer.draw(gl, SIZE, None, Default::default(), &composition)?;
                assert_eq!(pixel(gl, 1, 1), [0; 3]);
                assert_eq!(pixel(gl, 3, 3), [0, 0, 255]); // right bar
                assert_eq!(pixel(gl, 2, 5), [255; 3]); // bottom bar, not stretched
                Ok(())
            })
            .unwrap();
        // SAFETY: The original core context and target must be current again.
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            for (y, red) in [(0, 1.), (1, 0.)] {
                gl.scissor(0, y, 1, 1);
                gl.clear_color(red, 0., 1. - red, 0.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            gl.disable(glow::SCISSOR_TEST);
        }
        let frame = Frame {
            size: (1, 2),
            bottom_left: false,
        };
        compositor
            .run(target, surface, Some(frame), |_| Ok(()))
            .unwrap();
        // SAFETY: Simulate the core reusing its FBO without a new refresh.
        unsafe {
            gl.clear_color(1., 1., 1., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        compositor
            .run(target, surface, None, |renderer| {
                renderer.draw(gl, SIZE, Some(VIEWPORT), Default::default(), &composition)?;
                assert_eq!(pixel(gl, 1, 1), [0, 0, 255]);
                assert_eq!(pixel(gl, 1, 4), [0, 255, 0]);
                let [r, g, b] = pixel(gl, 2, 3);
                assert!(
                    r.abs_diff(128) <= 4 && g.abs_diff(127) <= 4 && b == 0,
                    "{r}, {g}, {b}"
                );
                assert_eq!(
                    renderer.capture(gl)?,
                    Some((1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]))
                );
                renderer.draw(
                    gl,
                    SIZE,
                    Some((0, 0, 4, 6)),
                    Default::default(),
                    &NativeComposition::default(),
                )?;
                assert_eq!(pixel(gl, 3, 0), [255, 0, 0]);
                assert_eq!(pixel(gl, 2, 5), [0, 0, 255]);
                // Crop one row at the top and two at the bottom. The split
                // stays four rows down, not halfway through the visible area.
                renderer.draw(
                    gl,
                    SIZE,
                    Some((-1, -1, 6, 10)),
                    Default::default(),
                    &NativeComposition::default(),
                )?;
                assert_eq!(pixel(gl, 0, 3), [255, 0, 0]);
                assert_eq!(pixel(gl, 3, 4), [0, 0, 255]);
                Ok(())
            })
            .unwrap();
        compositor.invalidate_frame();
        compositor
            .run(target, surface, None, |renderer| {
                renderer.draw(
                    gl,
                    SIZE,
                    renderer.frame.map(|_| VIEWPORT),
                    Default::default(),
                    &composition,
                )?;
                assert_eq!(pixel(gl, 1, 1), [0; 3]);
                let [r, g, b] = pixel(gl, 2, 3);
                assert!(r.abs_diff(128) <= 4 && g == 0 && b == 0, "{r}, {g}, {b}");
                assert!(renderer.capture(gl)?.is_none());
                Ok(())
            })
            .unwrap();
    });
}

#[test]
#[ignore = "requires desktop EGL"]
fn invalid_effect_restores_context_and_keeps_the_new_unfiltered_frame() {
    pbuffer(|target, compositor, surface| {
        let gl = &target.gl;
        // SAFETY: The prepared core framebuffer is current.
        unsafe {
            gl.clear_color(1., 0., 0., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        let bad = NativeComposition {
            effects: Arc::from([shader::NEAREST.into(), "not WGSL".into()]),
            overlay: None,
        };
        let mut frame = Frame {
            size: (1, 1),
            bottom_left: true,
        };
        compositor
            .run(target, surface, Some(frame), |renderer| {
                assert!(renderer.draw(gl, SIZE, Some(VIEWPORT), Default::default(), &bad)?);
                assert_eq!(pixel(gl, 1, 1), [255, 0, 0]);
                Ok(())
            })
            .unwrap();
        // SAFETY: Even a rejected composition restores the original context.
        unsafe {
            assert_eq!(
                gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                Some(target.framebuffer)
            );
            gl.clear_color(0., 1., 0., 0.);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        compositor
            .run(target, surface, None, |renderer| {
                assert_eq!(renderer.capture(gl)?, Some((1, 1, vec![255, 0, 0, 255])));
                Ok(())
            })
            .unwrap();
        frame.size = (2, 1);
        compositor
            .run(target, surface, Some(frame), |renderer| {
                assert_eq!(
                    renderer.capture(gl)?,
                    Some((2, 1, [0, 255, 0, 255].repeat(2)))
                );
                Ok(())
            })
            .unwrap();
    });
}

#[test]
#[ignore = "requires desktop EGL"]
fn native_fractional_coverage_follows_the_retained_picture_through_rotation() {
    let size = (640, 480);
    let frame = Frame {
        size: (240, 160),
        bottom_left: false,
    };
    sized_pbuffer(frame.size, size, |target, compositor, surface| {
        let gl = &target.gl;
        // SAFETY: The prepared core framebuffer is current. Mark just texel (1, 1).
        unsafe {
            gl.clear_color(0., 0., 0., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(1, 1, 1, 1);
            gl.clear_color(1., 1., 1., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.disable(glow::SCISSOR_TEST);
        }
        let check = |x, y, value: u8| {
            let rgb = pixel_at(gl, size, x, y);
            assert!(
                rgb.iter().all(|c| c.abs_diff(value) <= 4),
                "({x}, {y}): {rgb:?} vs {value}"
            );
        };
        let full = Some((0, 0, 640, 480));
        let stock = NativeComposition::default();
        compositor
            .run(target, surface, Some(frame), |renderer| {
                renderer.draw(gl, size, full, Default::default(), &stock)?;
                // 8/3 across, exactly 3 down. Ordinary linear would soften row 3.
                for (x, value) in [0, 0, 85, 255, 255, 85, 0, 0].into_iter().enumerate() {
                    for y in 2..=6 {
                        check(x as i32, y, if (3..6).contains(&y) { value } else { 0 });
                    }
                }
                Ok(())
            })
            .unwrap();
        // SAFETY: Reuse the core target. All subsequent draws must use the retained original.
        unsafe { gl.clear(glow::COLOR_BUFFER_BIT) };
        compositor
            .run(target, surface, None, |renderer| {
                // Fit leaves an odd bottom margin. At the leading corner
                // the two fractional weights multiply: (1/3) * (3 - 427/160).
                renderer.draw(
                    gl,
                    size,
                    Some((0, 26, 640, 427)),
                    Default::default(),
                    &stock,
                )?;
                check(2, 28, 28);
                check(3, 28, 84);
                check(3, 29, 255);
                // 480x320 looks like 2x until we undo the turn: source X now
                // runs upward at 4/3 and source Y runs to the right at 3x.
                renderer.draw(
                    gl,
                    size,
                    Some((80, 80, 480, 320)),
                    retroflux_video::Rotation::new(1),
                    &stock,
                )?;
                for x in 83..86 {
                    check(x, 399, 0);
                    check(x, 398, 170);
                    check(x, 397, 170);
                    check(x, 396, 0);
                }
                let mut custom = NativeComposition {
                    effects: Arc::from([shader::NEAREST.into()]),
                    overlay: None,
                };
                assert!(!renderer.draw(gl, size, full, Default::default(), &custom)?);
                check(2, 3, 0);
                check(3, 3, 255);
                custom.effects = Arc::from(["not WGSL".into()]);
                assert!(renderer.draw(gl, size, full, Default::default(), &custom)?);
                check(2, 3, 85);
                let (w, h, rgba) = renderer.capture(gl)?.unwrap();
                assert_eq!((w, h), frame.size);
                let marker = (w as usize + 1) * 4;
                assert_eq!(
                    &rgba[marker - 4..marker + 4],
                    &[0, 0, 0, 255, 255, 255, 255, 255]
                );
                Ok(())
            })
            .unwrap();
    });
}
