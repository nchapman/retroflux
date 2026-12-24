//! Direct Wayland presentation in the core's desktop GL context. As in
//! RetroArch 69a4f0e gl3.c, the core renders to a stable FBO and only the
//! final viewport pass targets framebuffer zero. Here that pass is one blit.

use std::ffi::c_void;

use glow::HasContext;
use khronos_egl as egl;
use libloading::Library;
use retroflux_libretro_sys::retro_hw_render_callback;

use super::{Gl, Target};
use crate::loader::native::NativeWindow;

const PLATFORM_WAYLAND_KHR: egl::Enum = 0x31d8;
type Create = unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void;
type Resize = unsafe extern "C" fn(*mut c_void, i32, i32, i32, i32);
type Destroy = unsafe extern "C" fn(*mut c_void);

pub(super) struct Surface {
    pub(super) surface: egl::Surface,
    window: NativeWindow,
    size: (u32, u32),
    handle: *mut c_void,
    resize: Resize,
    destroy: Destroy,
    _library: Library,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: Gl has destroyed the EGL surface and context. Both Wayland
        // handles and the library outlive this final use of the wrapper.
        unsafe { (self.destroy)(self.handle) };
    }
}

pub(super) fn create(
    request: retro_hw_render_callback,
    window: &NativeWindow,
) -> Result<Gl, String> {
    let egl = Gl::desktop_egl()?;
    let (connection, wl_surface) = window.handles()?;
    // SAFETY: The window holds the live wl_display used by this wl_surface.
    let display =
        unsafe { egl.get_platform_display(PLATFORM_WAYLAND_KHR, connection, &[egl::ATTRIB_NONE]) }
            .map_err(|e| format!("Wayland EGL display: {e}"))?;
    egl.initialize(display).map_err(|e| e.to_string())?;
    let config = window_config(egl, display)?;
    let mut gl = Gl::desktop(request, egl, display, config)?;
    let size = window.size();
    let (width, height) = dimensions(size)?;
    // SAFETY: System wayland-egl ABI. Resolve every function before creating
    // the wrapper and keep the library mapped through wl_egl_window_destroy.
    let (library, create, resize, destroy) = unsafe {
        let library = Library::new("libwayland-egl.so.1").map_err(|e| e.to_string())?;
        let create = *library
            .get::<Create>(c"wl_egl_window_create")
            .map_err(|e| e.to_string())?;
        let resize = *library
            .get::<Resize>(c"wl_egl_window_resize")
            .map_err(|e| e.to_string())?;
        let destroy = *library
            .get::<Destroy>(c"wl_egl_window_destroy")
            .map_err(|e| e.to_string())?;
        (library, create, resize, destroy)
    };
    // SAFETY: The borrowed wl_surface remains live via the retained window.
    let handle = unsafe { create(wl_surface, width, height) };
    if handle.is_null() {
        return Err("wl_egl_window_create failed".into());
    }
    // SAFETY: The Wayland platform expects a wl_egl_window on this display.
    let surface =
        unsafe { egl.create_platform_window_surface(display, config, handle, &[egl::ATTRIB_NONE]) }
            .map_err(|e| {
                // SAFETY: EGL did not acquire the new wrapper.
                unsafe { destroy(handle) };
                format!("Wayland EGL window surface: {e}")
            })?;
    gl.native = Some(Surface {
        surface,
        window: window.clone(),
        size,
        handle,
        resize,
        destroy,
        _library: library,
    });
    Ok(gl)
}

fn window_config(egl: &egl::DynamicInstance, display: egl::Display) -> Result<egl::Config, String> {
    let attrs = [
        egl::SURFACE_TYPE,
        egl::WINDOW_BIT,
        egl::RENDERABLE_TYPE,
        egl::OPENGL_BIT,
        egl::RED_SIZE,
        8,
        egl::GREEN_SIZE,
        8,
        egl::BLUE_SIZE,
        8,
        egl::NONE,
    ];
    let count = egl
        .matching_config_count(display, &attrs)
        .map_err(|e| e.to_string())?;
    let mut configs = Vec::with_capacity(count);
    egl.choose_config(display, &attrs, &mut configs)
        .map_err(|e| e.to_string())?;
    // The core's alpha isn't window opacity. Scaling needs a single-sample
    // destination, and eglSwapInterval silently clamps to the config minimum.
    for config in configs {
        let attr = |key| {
            egl.get_config_attrib(display, config, key)
                .map_err(|e| e.to_string())
        };
        // EGL size attributes are minima, not exact values. Avoid silently
        // selecting an XR30 surface for an eight-bit core.
        if attr(egl::BUFFER_SIZE)? == 24
            && attr(egl::ALPHA_SIZE)? == 0
            && attr(egl::SAMPLE_BUFFERS)? == 0
            && attr(egl::MIN_SWAP_INTERVAL)? == 0
        {
            return Ok(config);
        }
    }
    Err("no opaque, single-sample Wayland desktop GL config supporting swap interval zero".into())
}

fn dimensions((width, height): (u32, u32)) -> Result<(i32, i32), &'static str> {
    if width == 0 || height == 0 || width.max(height) > i32::MAX as u32 {
        return Err("invalid Wayland window dimensions");
    }
    Ok((width as i32, height as i32))
}

impl Gl {
    pub(super) fn present_native(
        &mut self,
        source: (u32, u32),
        aspect: Option<f32>,
    ) -> Result<(), String> {
        if !self.is_current() {
            return Err("invalid GL context".into());
        }
        let target = self.target.as_ref().ok_or("hardware frame before reset")?;
        let native = self.native.as_mut().ok_or("no native GL window")?;
        if self.egl.get_current_surface(egl::DRAW) != Some(native.surface) {
            return Err("invalid EGL draw surface".into());
        }
        let size = native.window.size();
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        if size != native.size {
            let (width, height) = dimensions(size)?;
            // SAFETY: Only the owner thread resizes this live wl_egl_window.
            unsafe { (native.resize)(native.handle, width, height, 0, 0) };
            native.size = size;
        }
        let viewport = native.window.viewport(size, source, aspect);
        target.blit_native(
            source,
            self.request.bottom_left_origin,
            size,
            viewport,
            glow::BACK,
        )?;
        let call = std::time::Instant::now();
        self.egl
            .swap_buffers(self.display, native.surface)
            .map_err(|e| format!("Wayland EGL swap: {e}"))?;
        native.window.presented(call);
        Ok(())
    }
}

impl Target {
    fn blit_native(
        &self,
        (width, height): (u32, u32),
        bottom_left: bool,
        output: (u32, u32),
        (x, y, w, h): (u32, u32, u32, u32),
        destination: u32,
    ) -> Result<(), &'static str> {
        self.clear_errors()?;
        let gl = &self.gl;
        let (y0, y1) = if bottom_left {
            (0, height)
        } else {
            (height, 0)
        };
        let top = output.1 - y;
        // SAFETY: The owning desktop GL context and window are current, and
        // the source fits the core FBO. Buffer selectors belong to the FBOs,
        // so save and restore them while their respective FBO is bound.
        unsafe {
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            let read_buffer = gl.get_parameter_i32(glow::READ_BUFFER) as u32;
            let draw_buffer = gl.get_parameter_i32(glow::DRAW_BUFFER) as u32;
            if read_buffer != glow::COLOR_ATTACHMENT0 {
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
            // DrawBuffer resets all remaining slots. Only DrawBuffers can
            // populate them, and it cannot select BACK or FRONT as a group.
            let mut selectors = Vec::new();
            if draw_buffer != destination {
                if matches!(
                    draw_buffer,
                    glow::NONE
                        | glow::FRONT_LEFT
                        | glow::BACK_LEFT
                        | glow::FRONT_RIGHT
                        | glow::BACK_RIGHT
                ) {
                    let count = gl.get_parameter_i32(glow::MAX_DRAW_BUFFERS) as u32;
                    selectors.push(draw_buffer);
                    for i in 1..count {
                        selectors.push(gl.get_parameter_i32(glow::DRAW_BUFFER0 + i) as u32);
                    }
                }
                gl.draw_buffer(destination);
            }
            let srgb = gl.is_enabled(glow::FRAMEBUFFER_SRGB);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            // Non-indexed changes would overwrite the other viewport enables.
            let indexed = (gl.version().major, gl.version().minor) >= (4, 1)
                || gl.supported_extensions().contains("GL_ARB_viewport_array");
            if scissor {
                if indexed {
                    gl.disable_draw_buffer(glow::SCISSOR_TEST, 0);
                } else {
                    gl.disable(glow::SCISSOR_TEST);
                }
            }
            if srgb {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
            let discard = gl.is_enabled(glow::RASTERIZER_DISCARD);
            if discard {
                gl.disable(glow::RASTERIZER_DISCARD);
            }
            if (w, h) != output {
                let [r, g, b, a] = gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK);
                gl.color_mask_draw_buffer(0, true, true, true, true);
                gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0., 0., 0., 1.]);
                gl.color_mask_draw_buffer(0, r, g, b, a);
            }
            gl.blit_framebuffer(
                0,
                y0 as i32,
                width as i32,
                y1 as i32,
                x as i32,
                (top - h) as i32,
                (x + w) as i32,
                top as i32,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            if discard {
                gl.enable(glow::RASTERIZER_DISCARD);
            }
            if srgb {
                gl.enable(glow::FRAMEBUFFER_SRGB);
            }
            if scissor {
                if indexed {
                    gl.enable_draw_buffer(glow::SCISSOR_TEST, 0);
                } else {
                    gl.enable(glow::SCISSOR_TEST);
                }
            }
            if read_buffer != glow::COLOR_ATTACHMENT0 {
                gl.read_buffer(read_buffer);
            }
            if !selectors.is_empty() {
                gl.draw_buffers(&selectors);
            } else if draw_buffer != destination {
                gl.draw_buffer(draw_buffer);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            if gl.get_error() != glow::NO_ERROR {
                return Err("native GL framebuffer blit failed");
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires desktop EGL"]
fn native_blit_scales_flips_and_restores_core_state() {
    unsafe extern "C" fn reset() {}
    // SAFETY: Only integers, bools and optional callbacks.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    request.context_reset = Some(reset);
    let mut core = Gl::create(request).unwrap();
    let _ = core.prepare(3, 3).unwrap();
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
        .create_pbuffer_surface(display, config, &[egl::WIDTH, 4, egl::HEIGHT, 7, egl::NONE])
        .unwrap();
    let current = core.bind().unwrap();
    egl.make_current(display, Some(surface), Some(surface), Some(core.context))
        .unwrap();
    let target = core.target.as_ref().unwrap();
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
        for bottom_left in [true, false] {
            gl.enable(u32::MAX); // stale error
            target
                .blit_native((1, 2), bottom_left, (4, 7), (1, 1, 2, 4), glow::FRONT)
                .unwrap();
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
                } else if (y < 4) == bottom_left {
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
    drop(current);
    egl.destroy_surface(display, surface).unwrap();
}
