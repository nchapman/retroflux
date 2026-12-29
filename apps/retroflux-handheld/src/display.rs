//! SDL owns the native display and context. Keep GLES calls on the window
//! thread, including destruction, and never read pixels back during play.
#![allow(unsafe_code)]

use std::rc::Rc;
use std::sync::Arc;

use glow::HasContext;
use retroflux_core::Geometry;
use retroflux_frontend::playback::log_launch;
use retroflux_frontend::ui::PresentedScene;
use retroflux_frontend::{AppResult, Presentation};
use retroflux_libretro::{GlesFences, GlesOutput};
use retroflux_ui::{Frame, GlesRenderer, Ui};
use retroflux_video::{FrameReceiver, GlesFrame, GlesReady, Scale, SoftwareVideo};
use sdl2::video::{GLContext, GLProfile, SwapInterval, Window};

#[cfg(all(test, feature = "parity"))]
mod bench;
#[cfg(all(test, feature = "parity"))]
mod scaling;
mod texture;
use texture::{Blitter, Texture};

use crate::Device;

// Field order matters: release GL objects before the context and window.
// SDL's WindowContext owns the VideoSubsystem, which in turn retains SDL.
pub struct Screen {
    ui: GlesRenderer,
    blitter: Blitter,
    frame: Texture,
    scene: PresentedScene,
    shared: [Texture; 5],
    fences: Option<GlesFences>,
    /// The shared frame that the GPU may still be sampling, and when it ends.
    sampling: Option<(GlesFrame, Arc<dyn GlesReady>)>,
    scale: Scale,
    max_viewport: [u32; 2],
    gl: Rc<glow::Context>,
    _context: GLContext,
    window: Window,
}

pub fn egl_hints() {
    // X11 can otherwise expose ES via GLX, with no EGL share group.
    // The hint was renamed by SDL3 (also used by sdl2-compat).
    sdl2::hint::set("SDL_VIDEO_X11_FORCE_EGL", "1");
    sdl2::hint::set("SDL_VIDEO_FORCE_EGL", "1");
}

pub fn window_refresh(window: &Window) -> Option<u32> {
    let display = window.display_index().ok()?;
    let mode = window.subsystem().current_display_mode(display).ok()?;
    millihertz(mode.refresh_rate)
}

fn millihertz(hertz: i32) -> Option<u32> {
    u32::try_from(hertz)
        .ok()?
        .checked_mul(1000)
        .filter(|&rate| rate > 0)
}

fn check_gl(gl: &glow::Context, phase: &str) -> Result<(), String> {
    // SAFETY: The window thread owns the current context. Drain all error
    // flags so a failed operation cannot poison the next draw.
    unsafe {
        let first = gl.get_error();
        if first == glow::NO_ERROR {
            return Ok(());
        }
        let mut errors = vec![first];
        loop {
            let error = gl.get_error();
            if error == glow::NO_ERROR {
                return Err(format!("GLES errors {phase}: {errors:#x?}"));
            }
            errors.push(error);
        }
    }
}

impl Screen {
    pub fn new(device: Device, fullscreen: bool) -> AppResult<Self> {
        Self::with_size(device, fullscreen, device.size())
    }

    fn with_size(device: Device, fullscreen: bool, (width, height): (u32, u32)) -> AppResult<Self> {
        egl_hints();
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let attributes = video.gl_attr();
        attributes.set_context_profile(GLProfile::GLES);
        attributes.set_context_version(2, 0);
        attributes.set_double_buffer(true);
        attributes.set_depth_size(0);
        let mut builder = video.window(device.title(), width, height);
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
        // GLES can silently clamp a viewport larger than the drawable.
        let mut max_viewport = [0; 2];
        // SAFETY: The current context returns two dimensions and both strings.
        let (renderer, driver) = unsafe {
            gl.get_parameter_i32_slice(glow::MAX_VIEWPORT_DIMS, &mut max_viewport);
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
            scene: PresentedScene::Library,
            shared: [
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
                Texture::new(gl.clone())?,
            ],
            // SAFETY: SDL keeps this display until the window goes. Screen drops
            // or retires its fence first, and workers join before that.
            fences: unsafe { GlesFences::current() },
            sampling: None,
            scale: Scale::Fit,
            max_viewport: max_viewport.map(|n| n as u32),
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
    pub fn output(&mut self) -> Result<GlesOutput, String> {
        // SAFETY: The window stays current on this thread, owns five distinct
        // textures and only samples them under leases in video() below.
        unsafe {
            self.gl.finish();
            self.sampling = None;
            GlesOutput::current(self.shared.each_ref().map(|t| t.id.0))
        }
    }

    /// Include launch transitions and pause, which draw through the UI path.
    pub fn showing_shared_frame(&self) -> bool {
        // Only a shared draw retires the cached software upload in video().
        self.scene == PresentedScene::Video && self.frame.empty()
    }

    pub fn showing_uploaded_frame(&self) -> bool {
        self.scene == PresentedScene::Video && !self.frame.empty()
    }

    /// Give back the last shared frame once the GPU has drawn it.
    fn end_sampling(&mut self) -> AppResult<()> {
        if let Some((_frame, fence)) = &self.sampling
            && !fence.wait()
        {
            return Err("GPU stopped drawing".into());
        }
        self.sampling = None;
        Ok(())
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
        if self.scene == PresentedScene::Library {
            log_launch("first frame acquired");
        }
        // Don't consume a pending image if an earlier operation failed.
        check_gl(&self.gl, "before video draw")?;
        let rotation = video.rotation();
        if let Some(frame) = video.gles_frame() {
            let viewport = rotation
                .fit_with_limit(size, frame.size, geometry, self.scale, self.max_viewport)
                .ok_or("Invalid GLES viewport")?;
            if !frame.wait() {
                return Err("GLES frame never finished".into());
            }
            let frame = frame.clone();
            self.end_sampling()?;
            self.blitter.draw(
                glow::NativeTexture(*frame.texture),
                frame.size,
                size.1,
                viewport,
                (rotation, frame.bottom_left),
            )?;
            // Complete sampling before releasing the lease back to the worker:
            // at the next draw, or here if the driver has no fences.
            match self.fences.and_then(GlesFences::insert) {
                Some(fence) => {
                    // SAFETY: The window thread owns the current context.
                    unsafe { self.gl.flush() };
                    self.sampling = Some((frame, fence));
                }
                // SAFETY: As above.
                None => unsafe { self.gl.finish() },
            }
            self.frame.clear();
            return Ok(());
        }
        if let Some((w, h, image)) = video.take_image_if_needed(self.frame.empty())? {
            self.frame.upload((w, h), image)?;
        }
        let viewport = rotation
            .fit_with_limit(
                size,
                self.frame.size(),
                geometry,
                self.scale,
                self.max_viewport,
            )
            .ok_or("Invalid video viewport")?;
        self.blitter.draw(
            self.frame.id,
            self.frame.size(),
            size.1,
            viewport,
            (rotation, false),
        )?;
        Ok(())
    }

    fn present(&mut self, scene: PresentedScene, before_present: impl FnOnce()) -> AppResult<()> {
        let first = scene == PresentedScene::Video && self.scene == PresentedScene::Library;
        if first {
            log_launch("first frame drawn, swapping");
        }
        check_gl(&self.gl, "before presentation")?;
        before_present();
        self.window.gl_swap_window();
        self.scene = scene;
        if first {
            log_launch("first swap returned");
        }
        Ok(())
    }
}

impl crate::renderer::Panel for Screen {
    fn refresh_millihertz(&self) -> Option<u32> {
        window_refresh(&self.window)
    }

    fn window_id(&self) -> Option<u32> {
        Some(self.window.id())
    }
}

impl Presentation for Screen {
    fn clear_frame(&mut self) {
        // SAFETY: The window thread owns the current context.
        unsafe { self.gl.finish() };
        self.sampling = None;
        self.scene = PresentedScene::Library;
        self.scale = Scale::Fit;
        self.frame.clear();
    }

    fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        // Also handle independently created channels and a switch to GLES
        // after launch. Already published RGBA frames remain valid.
        frames.prefer_rgb565();
        let Some((video, geometry)) = frames.latest() else {
            // Keep the library until the first publication. An empty selection
            // after a frame, however, retires the previous timeline.
            if self.scene.needs_clear() {
                self.frame.clear();
                self.begin();
                self.present(PresentedScene::Black, before_present)?;
            }
            return Ok(false);
        };
        self.begin();
        self.video(size, video, geometry)?;
        self.present(PresentedScene::Video, before_present)?;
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
        let has_video = background.is_some();
        if let Some((video, geometry)) = background {
            self.video(size, video, geometry)?;
        }
        self.ui.draw(ui, frame)?;
        self.present(self.scene.with_ui(has_video), before_present)?;
        Ok(false)
    }
}

#[cfg(test)]
#[test]
fn sdl_refresh_is_whole_hertz_or_unknown() {
    assert_eq!(millihertz(120), Some(120_000));
    assert_eq!(millihertz(0), None);
    assert_eq!(millihertz(-1), None);
    assert_eq!(millihertz(i32::MAX), None);
}

#[cfg(all(test, feature = "parity"))]
#[test]
#[ignore = "requires a 1024x768 GLES 2 display"]
fn stale_error_preserves_retained_texture_and_pending_upload() {
    use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

    let size = Device::Brick.size();
    let mut screen = Screen::new(Device::Brick, false).unwrap();
    let gl = screen.context();
    let (mut tx, mut rx) = retroflux_video::frame_channel();
    let mut publish = |color: u32| {
        tx.submit_frame(VideoFrame {
            data: &color.to_ne_bytes(),
            width: 1,
            height: 1,
            pitch: 4,
            format: PixelFormat::Xrgb8888,
        });
        tx.publish(Geometry {
            width: 1,
            height: 1,
            aspect_ratio: None,
        })
        .unwrap();
    };
    publish(0xff0000);
    screen.draw_latest(size, &mut rx, || {}).unwrap();
    publish(0x0000ff);
    // SAFETY: Invalid capability on the current GLES context; sets INVALID_ENUM.
    unsafe { gl.enable(glow::TEXTURE_2D) };
    let error = screen.draw_latest(size, &mut rx, || {}).unwrap_err();
    assert!(error.to_string().contains("before video draw"), "{error}");
    assert!(screen.showing_uploaded_frame());
    screen
        .draw_latest(size, &mut rx, || {
            let mut pixel = [0; 4];
            // SAFETY: Read one RGBA8 pixel from the current drawable before swap.
            unsafe {
                gl.read_pixels(
                    512,
                    384,
                    1,
                    1,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixel)),
                );
            }
            assert_eq!(pixel, [0, 0, 255, 255]);
        })
        .unwrap();
}

#[cfg(all(test, feature = "parity"))]
#[test]
#[ignore = "requires a 1024x768 GLES 2 display"]
fn odd_width_uploads_switch_format_and_restore_unpack_alignment() {
    use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

    let size = Device::Brick.size();
    let mut screen = Screen::new(Device::Brick, false).unwrap();
    let gl = screen.context();
    let (mut tx, mut rx) = retroflux_video::frame_channel();
    assert!(!screen.draw_latest(size, &mut rx, || {}).unwrap());
    let geometry = Geometry {
        width: 1,
        height: 2,
        aspect_ratio: None,
    };
    // SAFETY: Query the limit on this thread's current GLES context.
    let width = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) } as u32 + 1;
    let oversized = vec![[0; 2]; width as usize];
    assert!(
        screen
            .frame
            .upload(
                (width, 1),
                retroflux_video::SoftwareImage::Rgb565(&oversized)
            )
            .is_err()
    );
    assert!(screen.frame.empty());
    // SAFETY: A rejected allocation must restore unpack state and report its error.
    unsafe {
        assert_eq!(gl.get_parameter_i32(glow::UNPACK_ALIGNMENT), 4);
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    let red = bytemuck::cast_slice(&[0u16, 0xf800]);
    let blue = bytemuck::cast_slice(&[0u16, 0x001f]);
    let green = bytemuck::cast_slice(&[0u32, 0x00ff00]);
    for (format, data, expected) in [
        (PixelFormat::Rgb565, red, [255, 0, 0, 255]),
        (PixelFormat::Rgb565, blue, [0, 0, 255, 255]),
        (PixelFormat::Xrgb8888, green, [0, 255, 0, 255]),
        (PixelFormat::Rgb565, red, [255, 0, 0, 255]),
    ] {
        tx.submit_frame(VideoFrame {
            data,
            width: 1,
            height: 2,
            pitch: data.len() / 2,
            format,
        });
        tx.publish(geometry).unwrap();
        screen
            .draw_latest(size, &mut rx, || {
                let mut pixel = [0; 4];
                // SAFETY: Read one RGBA8 pixel from the bottom row before swap.
                unsafe {
                    assert_eq!(gl.get_parameter_i32(glow::UNPACK_ALIGNMENT), 4);
                    gl.read_pixels(
                        (size.0 / 2) as i32,
                        0,
                        1,
                        1,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(Some(&mut pixel)),
                    );
                }
                assert_eq!(pixel, expected);
            })
            .unwrap();
        let (video, _) = rx.latest().unwrap();
        let (_, _, image) = video.take_image_if_needed(true).unwrap().unwrap();
        assert_eq!(
            matches!(image, retroflux_video::SoftwareImage::Rgb565(_)),
            format == PixelFormat::Rgb565
        );
    }
}
