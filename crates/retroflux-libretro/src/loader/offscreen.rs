//! Native SDK hosts use the loader's devices, not its C callback route.

use std::any::Any;

use retroflux_core::graphics::{
    Api, Generation, Graphics, GraphicsError, RendererWork, SessionId, Video,
};
use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

use super::HardwareApi;

/// A lazy, owner-thread graphics provider for a native SDK session. No window
/// or libretro core is needed. By default, hardware frames are read back synchronously
/// as tightly packed Xrgb8888. Software frames and repeats pass through unchanged.
/// Keep this sink across steps and drop it to retire the renderer and device.
pub struct OffscreenVideo<S> {
    inner: S,
    preference: HardwareApi,
    active: Option<Active>,
    pending: Option<(u32, u32)>,
    pixels: Vec<u8>,
    readbacks: u64,
    #[cfg(all(target_os = "linux", feature = "gles"))]
    captures: u64,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    display: Option<(retroflux_gpu::Output, bool)>,
}

struct Active {
    session: SessionId,
    api: Api,
    device: Box<dyn Device>,
}

pub(super) trait Device {
    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError>;
    fn prepare(&mut self, extent: (u32, u32)) -> Result<Generation, GraphicsError>;
    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError>;
    fn read(&mut self, extent: (u32, u32), pixels: &mut Vec<u8>) -> Result<(), GraphicsError>;
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn connect(&mut self, output: retroflux_gpu::Output) -> Result<(), String>;
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn transfer(
        &mut self,
        extent: (u32, u32),
    ) -> Result<Option<retroflux_gpu::Frame>, GraphicsError>;
    #[cfg(all(target_os = "linux", feature = "gles"))]
    fn shared_gles(
        &mut self,
        _: (u32, u32),
    ) -> Result<Option<retroflux_video::GlesFrame>, GraphicsError> {
        Ok(None)
    }
    #[cfg(all(target_os = "linux", feature = "gles"))]
    fn capture_gles(&self, _: &retroflux_video::GlesFrame) -> Result<Vec<u8>, GraphicsError> {
        Err("not a GLES device".into())
    }
    fn discard(&mut self) {}
}

impl<S> OffscreenVideo<S> {
    /// Try the core's declared backends in order.
    pub fn new(inner: S) -> Self {
        Self::with_api(inner, HardwareApi::Auto)
    }

    /// Restrict device selection, for example to verify a particular renderer.
    /// A core's declared pixel fallback is still allowed; check `backend`.
    pub fn with_api(inner: S, preference: HardwareApi) -> Self {
        Self {
            inner,
            preference,
            active: None,
            pending: None,
            pixels: Vec::new(),
            readbacks: 0,
            #[cfg(all(target_os = "linux", feature = "gles"))]
            captures: 0,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            display: None,
        }
    }

    /// Attach a display before the first step. Required hardware transfers
    /// fail rather than falling back to readback if the sink declines a lease
    /// or the drivers cannot share images. Software-only cores bypass graphics.
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn connect_gpu(
        &mut self,
        context: (wgpu::Device, wgpu::Queue, wgpu::TextureFormat),
        required: bool,
    ) -> Result<(), crate::CoreError> {
        if self.active.is_some() || self.display.is_some() {
            return Err(crate::CoreError::Hardware(
                "connect the display once before stepping".into(),
            ));
        }
        let (device, queue, format) = context;
        let output = retroflux_gpu::Output::new(device, queue, format)
            .map_err(crate::CoreError::Hardware)?;
        self.display = Some((output, required));
        Ok(())
    }

    /// None before attaching, or when the session uses software pixels.
    pub fn backend(&self) -> Option<Api> {
        self.active.as_ref().map(|a| a.api)
    }

    /// Read a completed texture on the worker, independently of display
    /// readbacks. Returns top-down RGBA suitable for an unfiltered preview.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    pub fn capture_gles(
        &mut self,
        frame: &retroflux_video::GlesFrame,
    ) -> Result<Vec<u8>, GraphicsError> {
        let pixels = self
            .active
            .as_ref()
            .ok_or("no active GLES device")?
            .device
            .capture_gles(frame)?;
        self.captures += 1;
        Ok(pixels)
    }

    /// Successful explicit shared-texture reads, separate from display traffic.
    #[cfg(all(target_os = "linux", feature = "gles"))]
    pub fn gles_captures(&self) -> u64 {
        self.captures
    }

    pub fn readbacks(&self) -> u64 {
        self.readbacks
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S> std::borrow::Borrow<S> for OffscreenVideo<S> {
    fn borrow(&self) -> &S {
        &self.inner
    }
}

impl<S> std::borrow::BorrowMut<S> for OffscreenVideo<S> {
    fn borrow_mut(&mut self) -> &mut S {
        &mut self.inner
    }
}

impl<S: VideoSink> VideoSink for OffscreenVideo<S> {
    fn set_rotation(&mut self, turns: u32) -> bool {
        self.inner.set_rotation(turns)
    }

    fn graphics(&mut self) -> Option<&mut dyn Graphics> {
        Some(self)
    }

    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        // A software-only session skips prepare entirely. Do not report a
        // previous session's device as the producer of these pixels.
        self.pending = None;
        self.active = None;
        self.inner.submit_frame(frame);
    }

    fn submit_external(&mut self, resource: &dyn Any) -> bool {
        self.inner.submit_external(resource)
    }

    fn supports_repeat(&self) -> bool {
        self.inner.supports_repeat()
    }

    fn repeat_frame(&mut self) -> bool {
        self.inner.repeat_frame()
    }
}

fn check_extent((width, height): (u32, u32)) -> Result<(), GraphicsError> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
        return Err(format!("invalid offscreen extent {width}x{height}").into());
    }
    Ok(())
}

impl<S: VideoSink> Graphics for OffscreenVideo<S> {
    fn prepare(
        &mut self,
        session: SessionId,
        video: Video,
        extent: (u32, u32),
    ) -> Result<Option<Generation>, GraphicsError> {
        check_extent(extent)?;
        if self.pending.is_some() {
            return Err("unfinished offscreen frame".into());
        }
        if let Some(active) = &mut self.active {
            if active.session == session {
                return active.device.prepare(extent).map(Some);
            }
            self.active = None;
        }
        video.validate()?;
        let mut errors = Vec::new();
        for api in video.apis() {
            let result = match (api, self.preference) {
                #[cfg(feature = "gl")]
                (Api::Gl(req), HardwareApi::Auto | HardwareApi::GlCore) => {
                    super::hardware::offscreen::create(video, req, extent)
                }
                #[cfg(all(target_os = "linux", feature = "gles"))]
                (Api::Gles(req), preference) => {
                    super::hardware::offscreen::create_gles(video, req, extent, preference)
                }
                #[cfg(feature = "vulkan")]
                (Api::Vulkan(req), HardwareApi::Auto | HardwareApi::Vulkan) => {
                    super::vulkan::offscreen::create(video, req, extent)
                }
                _ => Err("not enabled for this host".into()),
            };
            match result {
                Ok((device, generation)) => {
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    let mut device = device;
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    if let Some((output, required)) = &self.display
                        && let Err(reason) = device.connect(output.clone())
                    {
                        if *required {
                            errors.push(format!("{api:?} GPU connection failed: {reason}"));
                            continue;
                        }
                        eprintln!("offscreen: {reason}; using readback");
                    }
                    if !errors.is_empty() {
                        eprintln!("offscreen: {}; selected {api:?}", errors.join("; "));
                    }
                    self.active = Some(Active {
                        session,
                        api,
                        device,
                    });
                    return Ok(Some(generation));
                }
                Err(error) => errors.push(format!("{api:?} unavailable: {error}")),
            }
        }
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if matches!(self.display, Some((_, true))) {
            return Err(format!("required GPU transfer unavailable: {}", errors.join("; ")).into());
        }
        if video.pixels().is_some() || !video.hardware() {
            if !errors.is_empty() {
                eprintln!("offscreen: {}; selected pixels", errors.join("; "));
            }
            Ok(None)
        } else {
            Err(format!("offscreen device creation failed: {}", errors.join("; ")).into())
        }
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        check_extent(extent)?;
        if self.pending.is_some() {
            return Err("duplicate offscreen frame".into());
        }
        let active = self
            .active
            .as_mut()
            .ok_or("offscreen render before prepare")?;
        active.device.render(picture, extent, invalidated)?;
        self.pending = Some(extent);
        Ok(())
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        if self.pending.is_some() {
            return Err("offscreen work after draw".into());
        }
        self.active
            .as_mut()
            .ok_or("offscreen work before prepare")?
            .device
            .work(work)
    }

    fn finish(&mut self) -> Result<(), GraphicsError> {
        let (width, height) = self.pending.take().ok_or("no pending offscreen frame")?;
        let active = self.active.as_mut().expect("rendered on active device");
        #[cfg(all(target_os = "linux", feature = "gles"))]
        if matches!(
            self.preference,
            HardwareApi::Gles2(_) | HardwareApi::SharedGles(_)
        ) {
            let frame = active
                .device
                .shared_gles((width, height))?
                .ok_or("missing shared GLES frame")?;
            return self
                .inner
                .submit_external(&frame)
                .then_some(())
                .ok_or_else(|| "sink rejected shared GLES texture".into());
        }
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        if let Some((_, required)) = &self.display {
            match active.device.transfer((width, height)) {
                Ok(Some(frame)) if self.inner.submit_external(&frame) => return Ok(()),
                Err(error) if *required => return Err(error),
                Ok(_) if *required => return Err("required GPU frame transfer unavailable".into()),
                Ok(Some(frame)) => {
                    // The transfer consumed the source commands. Capture the
                    // lease instead of submitting the source a second time.
                    let rgba = frame.pixels().ok_or("GPU capture failed")?;
                    self.pixels.clear();
                    for &[r, g, b, _] in rgba.as_chunks::<4>().0 {
                        self.pixels
                            .extend_from_slice(&u32::from_be_bytes([255, r, g, b]).to_ne_bytes());
                    }
                    self.publish_pixels(width, height);
                    return Ok(());
                }
                Err(error) => eprintln!("offscreen: {error}; trying readback"),
                Ok(None) => {}
            }
        }
        active.device.read((width, height), &mut self.pixels)?;
        self.publish_pixels(width, height);
        Ok(())
    }

    fn discard(&mut self) {
        self.pending = None;
        if let Some(active) = &mut self.active {
            active.device.discard();
        }
    }
}

impl<S: VideoSink> OffscreenVideo<S> {
    fn publish_pixels(&mut self, width: u32, height: u32) {
        self.readbacks += 1;
        self.inner.submit_frame(VideoFrame {
            data: &self.pixels,
            width,
            height,
            pitch: width as usize * 4,
            format: PixelFormat::Xrgb8888,
        });
    }
}
