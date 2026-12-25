use std::any::Any;

#[cfg(feature = "gl")]
use glow::HasContext;
#[cfg(feature = "gl")]
use retroflux_core::graphics::GlRequirements;
use retroflux_core::graphics::{
    Api, Backend, Driver, Generation, GraphicsError, RendererWork, Video,
};
#[cfg(feature = "gl")]
use retroflux_graphics::gl::GlContext;
#[cfg(all(target_os = "linux", feature = "gles"))]
use retroflux_graphics::gles::GlesContext;
#[cfg(feature = "gl")]
use retroflux_libretro_sys::{RETRO_HW_CONTEXT_OPENGL_CORE, retro_hw_render_callback};
#[cfg(feature = "gl")]
use std::ffi::CString;

#[cfg(feature = "gl")]
use super::Gl;
use super::Hardware;
use crate::loader::offscreen::Device;

struct GlDevice<B: Backend> {
    hardware: Hardware,
    driver: Option<Driver<B>>,
}

trait DrawContext: Backend {
    fn target(&mut self, fbo: u32);
}

#[cfg(feature = "gl")]
impl DrawContext for GlContext {
    fn target(&mut self, fbo: u32) {
        self.set_framebuffer(fbo);
    }
}

#[cfg(all(target_os = "linux", feature = "gles"))]
impl DrawContext for GlesContext {
    fn target(&mut self, fbo: u32) {
        self.set_framebuffer(fbo);
    }
}

#[cfg(all(target_os = "linux", feature = "gles"))]
pub(in crate::loader) fn create_gles(
    video: Video,
    req: retroflux_core::graphics::GlesRequirements,
    extent: (u32, u32),
    preference: super::HardwareApi,
) -> Result<(Box<dyn Device>, Generation), GraphicsError> {
    let (gl, context) = super::gles::create(preference, req.version, super::gles::descriptor(req))?;
    let mut hardware = Hardware::Gl(Box::new(gl));
    let _current = hardware.bind()?;
    resize(&mut hardware, extent)?;
    let driver = Driver::create(video, context, Api::Gles(req))?;
    let generation = driver.generation();
    Ok((
        Box::new(GlDevice {
            hardware,
            driver: Some(driver),
        }),
        generation,
    ))
}

#[cfg(feature = "gl")]
pub(in crate::loader) fn create(
    video: Video,
    req: GlRequirements,
    extent: (u32, u32),
) -> Result<(Box<dyn Device>, Generation), GraphicsError> {
    let gl = Gl::create(retro_hw_render_callback {
        context_type: RETRO_HW_CONTEXT_OPENGL_CORE,
        version_major: req.major.into(),
        version_minor: req.minor.into(),
        depth: req.depth || req.stencil,
        stencil: req.stencil,
        bottom_left_origin: req.bottom_left,
        context_reset: None,
        context_destroy: None,
        get_current_framebuffer: None,
        get_proc_address: None,
        cache_context: false,
        debug_context: false,
    })?;
    let mut hardware = Hardware::Gl(Box::new(gl));
    let _current = hardware.bind()?;
    // SAFETY: The owner keeps this desktop context and its GL implementation
    // alive, with a current-context guard around every renderer call.
    let context = unsafe {
        GlContext::load(|name| {
            let name = CString::new(name).expect("GL symbol");
            hardware
                .proc_address(&name)
                .map_or(std::ptr::null(), |f| f as *const _)
        })?
    };
    let version = context.gl().version();
    if (version.major, version.minor) < (req.major.into(), req.minor.into()) {
        return Err(format!("insufficient GL version {version:?}").into());
    }
    resize(&mut hardware, extent)?;
    let driver = Driver::create(video, context, Api::Gl(req))?;
    let generation = driver.generation();
    Ok((
        Box::new(GlDevice {
            hardware,
            driver: Some(driver),
        }),
        generation,
    ))
}

// Requires the owning context to be current. Never retire the previous FBO
// until the replacement and all its attachments are complete.
fn resize(hardware: &mut Hardware, (width, height): (u32, u32)) -> Result<(), GraphicsError> {
    let Hardware::Gl(gl) = hardware else {
        unreachable!()
    };
    if gl
        .target
        .as_ref()
        .is_some_and(|t| (t.width, t.height) == (width, height))
    {
        return Ok(());
    }
    let target = gl.create_target(width, height)?;
    if let Some(old) = gl.target.replace(target) {
        // SAFETY: Both targets belong to this current GL context.
        unsafe { old.destroy() };
    }
    Ok(())
}

impl<B: DrawContext> Device for GlDevice<B> {
    fn prepare(&mut self, extent: (u32, u32)) -> Result<Generation, GraphicsError> {
        let _current = self.hardware.bind()?;
        resize(&mut self.hardware, extent)?;
        Ok(self.driver.as_ref().unwrap().generation())
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        let _current = self.hardware.bind()?;
        self.driver.as_mut().unwrap().work(work)
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        let _current = self.hardware.bind()?;
        // The guest can reconfigure AV after prepare, before its first draw.
        resize(&mut self.hardware, extent)?;
        let driver = self.driver.as_mut().unwrap();
        driver
            .context_mut()
            .target(self.hardware.framebuffer() as u32);
        driver.render(picture, extent, invalidated)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn connect(&mut self, output: retroflux_gpu::Output) -> Result<(), String> {
        self.hardware.connect(output)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn transfer(
        &mut self,
        (width, height): (u32, u32),
    ) -> Result<Option<retroflux_gpu::Frame>, GraphicsError> {
        let _current = self.hardware.bind()?;
        Ok(self.hardware.render(width, height)?)
    }

    #[cfg(all(target_os = "linux", feature = "gles"))]
    fn shared_gles(
        &mut self,
        (width, height): (u32, u32),
    ) -> Result<Option<retroflux_video::GlesFrame>, GraphicsError> {
        let _current = self.hardware.bind()?;
        Ok(self.hardware.gles_frame(width, height)?)
    }

    #[cfg(all(target_os = "linux", feature = "gles"))]
    fn capture_gles(&self, frame: &retroflux_video::GlesFrame) -> Result<Vec<u8>, GraphicsError> {
        Ok(self.hardware.capture_gles(frame)?)
    }

    fn read(
        &mut self,
        (width, height): (u32, u32),
        pixels: &mut Vec<u8>,
    ) -> Result<(), GraphicsError> {
        let _current = self.hardware.bind()?;
        self.hardware.read(width, height, pixels)?;
        Ok(())
    }
}

impl<B: Backend> Drop for GlDevice<B> {
    fn drop(&mut self) {
        if let Ok(_current) = self.hardware.bind() {
            self.driver.take().unwrap().destroy();
        }
    }
}

#[cfg(all(test, feature = "gl"))]
mod tests {
    use super::*;
    use crate::OffscreenVideo;
    use retroflux_core::graphics::{Graphics, Renderer, Renderers, SessionId};
    use retroflux_core::{PixelFormat, VideoFrame, VideoSink};
    use retroflux_graphics::gl::GlFrame;

    struct Clear;
    impl Renderer<GlContext, ()> for Clear {
        const REQUIREMENTS: GlRequirements = GlRequirements::core(3, 3);

        fn create(_: &GlContext) -> Result<Self, GraphicsError> {
            Ok(Self)
        }

        fn render(&mut self, frame: GlFrame<'_>, _: &()) -> Result<(), GraphicsError> {
            let gl = frame.gl();
            // SAFETY: The host supplies a live FBO in the current context.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, frame.framebuffer());
                gl.clear_color(1., 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            Ok(())
        }
    }

    #[test]
    #[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
    fn resize_retires_framebuffer_and_packed_attachments_only_after_success() {
        // SAFETY: Only integers, bools and optional callbacks.
        let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
        request.context_type = RETRO_HW_CONTEXT_OPENGL_CORE;
        request.depth = true;
        request.stencil = true;
        let mut hardware = Hardware::Gl(Box::new(Gl::create(request).unwrap()));
        let _current = hardware.bind().unwrap();
        resize(&mut hardware, (2, 2)).unwrap();
        let Hardware::Gl(core) = &hardware else {
            unreachable!()
        };
        let old = core.target.as_ref().unwrap();
        let fbo = old.framebuffer;
        let attachments = old.attachments.clone();
        assert_eq!(attachments.len(), 2);
        assert!(resize(&mut hardware, (u32::MAX, 2)).is_err());
        hardware.read(2, 2, &mut Vec::new()).unwrap();
        resize(&mut hardware, (3, 2)).unwrap();
        let Hardware::Gl(core) = &hardware else {
            unreachable!()
        };
        let gl = &core.target.as_ref().unwrap().gl;
        // SAFETY: Query the old names in their still-current owning context.
        unsafe {
            assert!(!gl.is_framebuffer(fbo));
            for attachment in attachments {
                assert!(!gl.is_renderbuffer(attachment));
            }
        }
        hardware.read(3, 2, &mut Vec::new()).unwrap();
    }

    struct Capture(Vec<u8>);
    impl VideoSink for Capture {
        fn submit_frame(&mut self, frame: VideoFrame<'_>) {
            assert_eq!(frame.format, PixelFormat::Xrgb8888);
            assert_eq!((frame.width, frame.height, frame.pitch), (3, 2, 12));
            self.0.extend_from_slice(frame.data);
        }
    }

    #[test]
    #[cfg_attr(target_os = "linux", ignore = "requires desktop EGL")]
    fn resized_frames_publish_only_on_finish_and_sessions_get_distinct_devices() {
        let video = Renderers::new().with::<GlContext, Clear>().video();
        let mut host = OffscreenVideo::new(Capture(Vec::new()));
        let id = SessionId::new();
        assert_eq!(host.backend(), None);
        let first = host.prepare(id, video, (1, 1)).unwrap().unwrap();
        host.render(&(), (1, 1), true).unwrap();
        host.discard();
        assert!(host.finish().is_err());
        assert_eq!(host.prepare(id, video, (1, 1)).unwrap(), Some(first));
        host.render(&(), (3, 2), false).unwrap();
        assert!(host.inner().0.is_empty());
        assert_eq!(host.readbacks(), 0);
        host.finish().unwrap();
        assert_eq!(host.inner().0, 0xffff0000u32.to_ne_bytes().repeat(6));
        assert_eq!(host.readbacks(), 1);
        let second = host
            .prepare(SessionId::new(), video, (3, 2))
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    #[test]
    #[ignore = "requires matching Vulkan and desktop GL devices with external FD support"]
    fn display_lease_survives_resize_and_declining_sink_obeys_required() {
        #[derive(Default)]
        struct Sink {
            first: Option<retroflux_gpu::Frame>,
            pixels: Vec<u8>,
        }
        impl VideoSink for Sink {
            fn submit_external(&mut self, resource: &dyn Any) -> bool {
                let frame = resource.downcast_ref::<retroflux_gpu::Frame>().unwrap();
                if self.first.is_some() {
                    return false;
                }
                self.first = Some(frame.clone());
                true
            }
            fn submit_frame(&mut self, frame: VideoFrame<'_>) {
                self.pixels.extend_from_slice(frame.data);
            }
        }

        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
        let video = Renderers::new().with::<GlContext, Clear>().video();
        for required in [true, false] {
            let mut host = OffscreenVideo::new(Sink::default());
            host.connect_gpu(
                (
                    device.clone(),
                    queue.clone(),
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ),
                required,
            )
            .unwrap();
            let id = SessionId::new();
            host.prepare(id, video, (1, 1)).unwrap().unwrap();
            host.render(&(), (1, 1), true).unwrap();
            host.finish().unwrap();
            assert_eq!(host.readbacks(), 0);
            host.prepare(id, video, (3, 2)).unwrap().unwrap();
            host.render(&(), (3, 2), false).unwrap();
            assert_eq!(host.finish().is_err(), required);
            assert_eq!(host.readbacks(), u64::from(!required));
            let sink = host.into_inner();
            assert_eq!(sink.first.unwrap().pixels().unwrap(), [255, 0, 0, 255]);
            assert_eq!(
                sink.pixels,
                0xffff0000u32
                    .to_ne_bytes()
                    .repeat(if required { 0 } else { 6 })
            );
        }
    }
}
