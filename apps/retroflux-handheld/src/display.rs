//! SDL owns the native display and context. Keep GLES calls on the window
//! thread, including destruction, and never read pixels back during play.
#![allow(unsafe_code)]

use std::rc::Rc;

use glow::HasContext;
use retroflux_core::Geometry;
use retroflux_frontend::{AppResult, Presentation};
use retroflux_libretro::GlesOutput;
use retroflux_native::log_launch;
use retroflux_ui::{Frame, GlesRenderer, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo, Viewport, notification};
use sdl2::video::{GLContext, GLProfile, SwapInterval, Window};

mod texture;
use texture::{Blitter, Texture};

use crate::Device;

// Field order matters: release GL objects before the context and window.
// SDL's WindowContext owns the VideoSubsystem, which in turn retains SDL.
pub struct Screen {
    ui: GlesRenderer,
    blitter: Blitter,
    frame: Texture,
    first_frame: bool,
    notice: Texture,
    shared: [Texture; 4],
    message: Option<String>,
    scale: Scale,
    scanlines: bool,
    gl: Rc<glow::Context>,
    _context: GLContext,
    window: Window,
}

impl Screen {
    pub fn new(device: Device, fullscreen: bool) -> AppResult<Self> {
        // X11 can otherwise expose ES via GLX, with no EGL share group.
        // The hint was renamed by SDL3 (also used by sdl2-compat).
        sdl2::hint::set("SDL_VIDEO_X11_FORCE_EGL", "1");
        sdl2::hint::set("SDL_VIDEO_FORCE_EGL", "1");
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let attributes = video.gl_attr();
        attributes.set_context_profile(GLProfile::GLES);
        attributes.set_context_version(2, 0);
        attributes.set_double_buffer(true);
        attributes.set_depth_size(0);
        let (width, height) = device.size();
        let title = match device {
            Device::Brick => "Retroflux — TrimUI Brick",
            Device::Rg40xxV => "Retroflux — Anbernic RG40XX V",
        };
        let mut builder = video.window(title, width, height);
        builder.opengl().position_centered();
        if fullscreen {
            builder.fullscreen_desktop();
            sdl.mouse().show_cursor(false);
        }
        let window = builder.build()?;
        let context = window.gl_create_context()?;
        window.gl_make_current(&context)?;
        if window.drawable_size() != (width, height) {
            return Err(format!(
                "Expected a {width}x{height} {device:?} surface, got {:?}",
                window.drawable_size()
            )
            .into());
        }
        if let Err(error) = video.gl_set_swap_interval(SwapInterval::VSync) {
            eprintln!("Retroflux: cannot enable vsync: {error}");
        }
        // SAFETY: SDL resolves functions from this thread's current context,
        // which outlives all users and stays current throughout the event loop.
        let gl = Rc::new(unsafe {
            glow::Context::from_loader_function(|s| video.gl_get_proc_address(s).cast())
        });
        let version = gl.version();
        if !version.is_embedded || version.major < 2 {
            return Err(format!("Expected GLES 2 or newer, got {version:?}").into());
        }
        // SAFETY: Both names are valid string queries on the current GLES context.
        let (renderer, driver) = unsafe {
            (
                gl.get_parameter_string(glow::RENDERER),
                gl.get_parameter_string(glow::VERSION),
            )
        };
        eprintln!(
            "{device:?} {width}x{height}, SDL {} ({}), {driver}, {renderer}",
            sdl2::version::version(),
            video.current_video_driver()
        );
        Ok(Self {
            // SAFETY: Screen owns this thread's only context, keeps it current
            // through UI drop and uses default unpack state for RGBA8 uploads.
            ui: unsafe { GlesRenderer::new(gl.clone())? },
            blitter: Blitter::new(gl.clone())?,
            frame: Texture::new(gl.clone())?,
            first_frame: true,
            notice: Texture::new(gl.clone())?,
            shared: [
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
            ],
            message: None,
            scale: Scale::Fit,
            scanlines: false,
            gl,
            _context: context,
            window,
        })
    }

    #[cfg(all(test, feature = "parity"))]
    pub fn context(&self) -> Rc<glow::Context> {
        self.gl.clone()
    }

    /// The host owns one game at a time and drops it (joining the worker)
    /// before this screen, including on error.
    pub fn output(&self) -> Result<GlesOutput, String> {
        // SAFETY: The window stays current on this thread, owns four distinct
        // textures and only samples them under leases in video() below.
        unsafe {
            self.gl.finish();
            GlesOutput::current(self.shared.each_ref().map(|t| t.id.0))
        }
    }

    /// The window probe must not pass on SDK pixel fallback. A shared draw
    /// retires the cached software upload; clearing the game resets first_frame.
    pub fn showing_shared_frame(&self) -> bool {
        !self.first_frame && self.frame.empty()
    }

    fn begin(&self) {
        // SAFETY: The current GLES context has the default framebuffer bound.
        unsafe {
            self.gl.clear_color(0., 0., 0., 1.);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    fn video(
        &mut self,
        size: (u32, u32),
        video: &mut SoftwareVideo,
        geometry: Geometry,
    ) -> AppResult<()> {
        if let Some(frame) = video.gles_frame() {
            let viewport = Viewport::fit(size, frame.size, geometry, self.scale)
                .ok_or("Invalid GLES viewport")?;
            self.blitter.draw(
                glow::NativeTexture(*frame.texture),
                frame.size.1,
                size.1,
                viewport,
                self.scanlines,
                frame.bottom_left,
            );
            // SAFETY: Complete sampling before releasing the lease back to
            // the worker. The GLES 2 baseline doesn't include fence sync.
            unsafe { self.gl.finish() };
            self.frame.clear();
            return Ok(());
        }
        if let Some((w, h, rgba)) = video.take_upload_if_needed(self.frame.empty())? {
            self.frame.upload((w, h), rgba)?;
        }
        let viewport = Viewport::fit(size, self.frame.size(), geometry, self.scale)
            .ok_or("Invalid video viewport")?;
        self.blitter.draw(
            self.frame.id,
            self.frame.size().1,
            size.1,
            viewport,
            self.scanlines,
            false,
        );
        Ok(())
    }

    fn present(&self, before_present: impl FnOnce()) -> AppResult<()> {
        // SAFETY: Query errors before swapping the current SDL drawable.
        let error = unsafe { self.gl.get_error() };
        if error != glow::NO_ERROR {
            return Err(format!("GLES presentation error: {error:#x}").into());
        }
        before_present();
        self.window.gl_swap_window();
        Ok(())
    }
}

impl Presentation for Screen {
    fn clear_frame(&mut self) {
        self.first_frame = true;
        self.scale = Scale::Fit;
        self.scanlines = false;
        self.frame.clear();
        self.set_notification(None);
    }

    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }
    fn set_scanlines(&mut self, enabled: bool) -> AppResult<()> {
        self.scanlines = enabled;
        Ok(())
    }
    fn set_notification(&mut self, message: Option<&str>) {
        self.notice.clear();
        self.message = message
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect());
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let Some((video, geometry)) = frames.latest() else {
            return Ok(false);
        };
        if self.first_frame {
            log_launch("first frame acquired");
        }
        self.begin();
        self.video(size, video, geometry)?;
        if let Some(text) = self.message.take() {
            let (w, h, pixels) = notification::rasterize(&text);
            self.notice.upload((w, h), bytemuck::cast_slice(&pixels))?;
        }
        if !self.notice.empty() {
            self.blitter.draw(
                self.notice.id,
                self.notice.size().1,
                size.1,
                notification::viewport(size, self.notice.size()),
                false,
                false,
            );
        }
        if self.first_frame {
            log_launch("first frame drawn, swapping");
        }
        self.present(before_present)?;
        if self.first_frame {
            log_launch("first swap returned");
            self.first_frame = false;
        }
        Ok(true)
    }

    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        self.begin();
        if let Some((video, geometry)) = background {
            self.video(size, video, geometry)?;
        }
        self.ui.draw(ui, frame)?;
        self.present(before_present)?;
        Ok(false)
    }
}
