//! Native Wayland GL. As in RetroArch 69a4f0e (gl3.c:3788–4181), draw
//! the filter chain before the menu and notifications. Our independent
//! retained frame also permits redraw after the core reuses its target.

use std::ffi::c_void;

use khronos_egl as egl;
use libloading::Library;
use retroflux_libretro_sys::retro_hw_render_callback;

use super::{Gl, Target};
use crate::loader::native::{Capture, NativeWindow};
use context::Compositor;

mod context;
mod renderer;
mod shader;
#[cfg(test)]
mod tests;

type Size = (u32, u32);
type Rect = (u32, u32, u32, u32);

#[derive(Clone, Copy)]
struct Frame {
    size: Size,
    bottom_left: bool,
    aspect: Option<f32>,
}

const PLATFORM_WAYLAND_KHR: egl::Enum = 0x31d8;
type Create = unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void;
type Resize = unsafe extern "C" fn(*mut c_void, i32, i32, i32, i32);
type Destroy = unsafe extern "C" fn(*mut c_void);

pub(super) struct Surface {
    pub(super) surface: egl::Surface,
    compositor: Compositor,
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
    let compositor = Compositor::new(&gl, config)?;
    // EGL needs a nonempty wrapper even before the window is drawable.
    let size = window.drawable_size().unwrap_or((1, 1));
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
        compositor,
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
    pub(super) fn present_native(&mut self, size: Size, aspect: Option<f32>) -> Result<(), String> {
        self.draw_native(Some(Frame {
            size,
            bottom_left: self.request.bottom_left_origin,
            aspect,
        }))
    }

    pub(super) fn invalidate_native(&mut self) {
        if let Some(native) = &mut self.native {
            native.compositor.invalidate_frame();
        }
    }

    pub(super) fn redraw_native(&mut self) -> Result<(), String> {
        self.draw_native(None)
    }

    pub(super) fn capture_native(&mut self) -> Result<Option<Capture>, String> {
        let (target, native) = self.native_target()?;
        native
            .compositor
            .run(target, native.surface, None, |renderer| {
                renderer.capture(&target.gl)
            })
    }

    fn native_target(&mut self) -> Result<(&Target, &mut Surface), String> {
        if !self.is_current() {
            return Err("invalid GL context".into());
        }
        let target = self
            .target
            .as_deref()
            .ok_or("hardware frame before reset")?;
        let native = self.native.as_mut().ok_or("no native GL window")?;
        if self.egl.get_current_surface(egl::DRAW) != Some(native.surface)
            || self.egl.get_current_surface(egl::READ) != Some(native.surface)
        {
            return Err("invalid EGL window surface".into());
        }
        Ok((target, native))
    }

    fn draw_native(&mut self, frame: Option<Frame>) -> Result<(), String> {
        let (egl, display) = (self.egl, self.display);
        let (target, native) = self.native_target()?;
        let drawable = native.window.drawable_size();
        if let Some(size) = drawable
            && size != native.size
        {
            let (width, height) = dimensions(size)?;
            // SAFETY: Only the owner thread resizes this live wl_egl_window.
            unsafe { (native.resize)(native.handle, width, height, 0, 0) };
            native.size = size;
        }
        native
            .compositor
            .run(target, native.surface, frame, |renderer| {
                // Retain the core frame even when there is nothing to swap.
                let Some(size) = drawable else {
                    return Ok(());
                };
                let window = &native.window;
                let viewport = renderer
                    .frame
                    .map(|f| window.viewport(size, f.size, f.aspect));
                if renderer.draw(
                    &target.gl,
                    size,
                    viewport,
                    window.rotation(),
                    &window.composition(),
                )? {
                    window.reject_effect();
                }
                #[cfg(feature = "test-composition")]
                if let Some(probe) = &window.gl_probe
                    && let Ok(reply) = probe.try_recv()
                {
                    use glow::HasContext;
                    let (w, h) = size;
                    let mut pixels = vec![0; w as usize * h as usize * 4];
                    // SAFETY: The private context owns the current drawable;
                    // RGBA rows are tightly packed, with no pixel pack buffer.
                    unsafe {
                        target.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                        target.gl.read_pixels(
                            0,
                            0,
                            w as i32,
                            h as i32,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelPackData::Slice(Some(&mut pixels)),
                        );
                    }
                    let _ = reply.send((w, h, pixels));
                }
                let call = std::time::Instant::now();
                egl.swap_buffers(display, native.surface)
                    .map_err(|e| format!("Wayland EGL swap: {e}"))?;
                window.presented(call);
                Ok(())
            })
    }
}
