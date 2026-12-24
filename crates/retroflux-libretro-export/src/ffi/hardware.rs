//! Frontend-owned device, export-owned renderer. SET_HW_RENDER installs the
//! callbacks, not a device (RetroArch 69a4f0e, runloop.c:2274-2336).
use std::any::Any;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use retroflux_core::graphics::{Api, Generation, Graphics, GraphicsError, SessionId, Video};

use super::{Callbacks, callbacks::VideoBridge};
use crate::sys;

#[cfg(feature = "gl")]
mod gl;
#[cfg(feature = "vulkan")]
mod vulkan;

trait Device {
    fn generation(&self) -> Generation;
    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError>;
    fn finish(&mut self) -> Result<(), GraphicsError> {
        Ok(())
    }
    fn discard(&mut self) {}
    fn repeated(&mut self) {}
    fn destroy(self: Box<Self>) -> Result<(), GraphicsError>;
}

pub(super) struct Hardware {
    pub api: Api,
    session: SessionId,
    request: Box<sys::retro_hw_render_callback>,
    device: Option<Box<dyn Device>>,
}

fn kind(api: Api) -> u32 {
    match api {
        Api::Gl(_) => sys::RETRO_HW_CONTEXT_OPENGL_CORE,
        Api::Vulkan => sys::RETRO_HW_CONTEXT_VULKAN,
    }
}

fn supported(api: Api) -> bool {
    match api {
        Api::Gl(_) => cfg!(all(
            feature = "gl",
            any(target_os = "linux", target_os = "macos")
        )),
        Api::Vulkan => cfg!(all(feature = "vulkan", target_os = "linux")),
    }
}

impl Hardware {
    pub fn negotiate(
        video: Video,
        session: SessionId,
        cb: &Callbacks,
        reset: extern "C" fn(),
        destroy: extern "C" fn(),
        failed: &AtomicBool,
    ) -> Option<Self> {
        let env = cb.environment?;
        if !video.apis().any(supported) {
            return None;
        }
        // A false result can still carry a fixed preference. NONE is also
        // the untouched value on frontends predating this query.
        let mut preferred = sys::RETRO_HW_CONTEXT_NONE;
        // SAFETY: synchronous output of one retro_hw_context_type.
        let flexible = unsafe {
            env(
                sys::RETRO_ENVIRONMENT_GET_PREFERRED_HW_RENDER,
                ptr::from_mut(&mut preferred).cast(),
            )
        };
        let mut candidates: Vec<_> = video
            .apis()
            .filter(|&api| {
                supported(api)
                    && (preferred == sys::RETRO_HW_CONTEXT_NONE
                        || flexible
                        || preferred == kind(api))
            })
            .collect();
        candidates.sort_by_key(|&api| kind(api) != preferred);
        for api in candidates {
            if failed.load(Relaxed) {
                break;
            }
            let mut request = Box::new(sys::retro_hw_render_callback {
                context_type: kind(api),
                context_reset: Some(reset),
                context_destroy: Some(destroy),
                get_current_framebuffer: None,
                get_proc_address: None,
                depth: false,
                stencil: false,
                bottom_left_origin: false,
                version_major: 0,
                version_minor: 0,
                cache_context: false,
                debug_context: false,
            });
            if let Api::Gl(req) = api {
                request.version_major = req.major.into();
                request.version_minor = req.minor.into();
                request.depth = req.depth || req.stencil;
                request.stencil = req.stencil;
                request.bottom_left_origin = req.bottom_left;
            }
            // SAFETY: stable in/out descriptor, callbacks live through deinit.
            if unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_HW_RENDER,
                    ptr::from_mut(&mut *request).cast(),
                )
            } {
                return Some(Self {
                    api,
                    session,
                    request,
                    device: None,
                });
            }
        }
        None
    }

    pub fn reset(&mut self, video: Video, cb: &Callbacks) -> Result<(), GraphicsError> {
        self.device = Some(self.create(video, cb)?);
        Ok(())
    }

    fn create(&self, _video: Video, _cb: &Callbacks) -> Result<Box<dyn Device>, GraphicsError> {
        if self.request.context_type != kind(self.api) {
            return Err("frontend changed context type".into());
        }
        match self.api {
            #[cfg(feature = "gl")]
            Api::Gl(req) => gl::create(_video, req, &self.request),
            #[cfg(feature = "vulkan")]
            Api::Vulkan => vulkan::create(_video, _cb),
            #[cfg(not(all(feature = "gl", feature = "vulkan")))]
            _ => Err("unsupported hardware context".into()),
        }
    }

    pub fn attached(&self) -> bool {
        self.device.is_some()
    }

    pub fn abandon(&mut self) {
        self.device = None;
    }

    pub fn destroy(&mut self) -> Result<(), GraphicsError> {
        if let Some(device) = self.device.take() {
            device.destroy()?;
        }
        Ok(())
    }

    pub fn repeated(&mut self) {
        if let Some(device) = &mut self.device {
            device.repeated();
        }
    }
}

impl VideoBridge<'_> {
    fn device(&mut self) -> Result<&mut dyn Device, GraphicsError> {
        if self.bridge.failed.load(Relaxed) {
            return Err("frontend callback failed".into());
        }
        let hw = self.hardware.as_mut().ok_or("hardware not negotiated")?;
        let device = hw.device.as_mut().ok_or("hardware context not reset")?;
        Ok(device.as_mut())
    }
}

impl Graphics for VideoBridge<'_> {
    fn prepare(
        &mut self,
        session: SessionId,
        _: Video,
        _: (u32, u32),
    ) -> Result<Option<Generation>, GraphicsError> {
        if self
            .hardware
            .as_ref()
            .is_none_or(|hw| hw.session != session)
        {
            return Err("hardware session mismatch".into());
        }
        if self.bridge.cb.video.is_none() {
            return Err("missing video refresh callback".into());
        }
        Ok(Some(self.device()?.generation()))
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        let geometry = self.bridge.av.get().geometry;
        if self.pending.is_some() || extent != (geometry.width, geometry.height) {
            return Err("invalid hardware submission".into());
        }
        self.device()?.render(picture, extent, invalidated)?;
        self.pending = Some(extent);
        Ok(())
    }

    fn finish(&mut self) -> Result<(), GraphicsError> {
        let (width, height) = self.pending.take().ok_or("missing hardware submission")?;
        let refresh = self
            .bridge
            .cb
            .video
            .ok_or("missing video refresh callback")?;
        self.device()?.finish()?;
        if self.bridge.failed.load(Relaxed) {
            return Err("hardware handoff failed".into());
        }
        // SAFETY: SET_HW_RENDER succeeded. RETRO_HW_FRAME_BUFFER_VALID is
        // the ABI sentinel (void *)-1, never an address to dereference.
        unsafe { refresh(ptr::without_provenance(usize::MAX), width, height, 0) };
        if self.bridge.failed.load(Relaxed) {
            return Err("hardware refresh failed".into());
        }
        self.bridge.last_pitch.set(Some(0));
        trace!("video format=hardware width={width} height={height} pitch=0 duplicate=false");
        Ok(())
    }

    fn discard(&mut self) {
        self.pending = None;
        if let Ok(device) = self.device() {
            device.discard();
        }
    }
}
