//! Frontend-owned device, export-owned renderer. SET_HW_RENDER installs the
//! callbacks, not a device (RetroArch 69a4f0e, runloop.c:2274-2336).
use std::any::Any;
use std::cell::RefMut;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use retroflux_core::graphics::{
    Api, Generation, GlesVersion, Graphics, GraphicsError, RendererWork, SessionId, Video,
};

use super::{Callbacks, callbacks::VideoBridge};
use crate::sys;

#[cfg(any(feature = "gl", feature = "gles"))]
mod gl;
#[cfg(feature = "vulkan")]
mod vulkan;

trait Device {
    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError>;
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
        Api::Gles(req) => match req.version {
            GlesVersion::Es20 => sys::RETRO_HW_CONTEXT_OPENGLES2,
            GlesVersion::Es30 => sys::RETRO_HW_CONTEXT_OPENGLES3,
            GlesVersion::Es31 | GlesVersion::Es32 => sys::RETRO_HW_CONTEXT_OPENGLES_VERSION,
        },
        Api::Vulkan(_) => sys::RETRO_HW_CONTEXT_VULKAN,
    }
}

fn supported(api: Api) -> bool {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return false;
    }
    match api {
        Api::Gl(_) => cfg!(feature = "gl"),
        Api::Gles(_) => cfg!(feature = "gles"),
        Api::Vulkan(_) => cfg!(feature = "vulkan"),
    }
}

fn apply_preference(candidates: &mut Vec<Api>, preferred: u32, flexible: bool) {
    if preferred == sys::RETRO_HW_CONTEXT_NONE {
        return;
    }
    // RetroArch 69a4f0e (runloop.c:724-855,2226-2312) reports the driver
    // even on GLES builds. SET_HW_RENDER decides which GLES tiers work.
    let desktop_gl = matches!(
        preferred,
        sys::RETRO_HW_CONTEXT_OPENGL | sys::RETRO_HW_CONTEXT_OPENGL_CORE
    );
    if !flexible {
        candidates
            .retain(|&api| kind(api) == preferred || (desktop_gl && matches!(api, Api::Gles(_))));
    }
    candidates.sort_by_key(|&api| {
        if kind(api) == preferred {
            0
        } else if desktop_gl && matches!(api, Api::Gl(_) | Api::Gles(_)) {
            1
        } else {
            2
        }
    });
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
        trace!("hardware preferred={preferred} flexible={flexible}");
        let mut candidates: Vec<_> = video.apis().filter(|&api| supported(api)).collect();
        apply_preference(&mut candidates, preferred, flexible);
        for api in candidates {
            if failed.load(Relaxed) {
                break;
            }
            let context_type = kind(api);
            let ((major, minor), depth, stencil, bottom_left_origin) = match api {
                Api::Gl(req) => (
                    (req.major, req.minor),
                    req.depth,
                    req.stencil,
                    req.bottom_left,
                ),
                Api::Gles(req) => {
                    let version = if context_type == sys::RETRO_HW_CONTEXT_OPENGLES_VERSION {
                        req.version.numbers()
                    } else {
                        (0, 0)
                    };
                    (version, req.depth, req.stencil, req.bottom_left)
                }
                Api::Vulkan(_) => ((0, 0), false, false, false),
            };
            let mut request = Box::new(sys::retro_hw_render_callback {
                context_type,
                context_reset: Some(reset),
                context_destroy: Some(destroy),
                get_current_framebuffer: None,
                get_proc_address: None,
                depth: depth || stencil,
                stencil,
                bottom_left_origin,
                version_major: major.into(),
                version_minor: minor.into(),
                cache_context: false,
                debug_context: false,
            });
            // SAFETY: stable in/out descriptor, callbacks live through deinit.
            let accepted = unsafe {
                env(
                    sys::RETRO_ENVIRONMENT_SET_HW_RENDER,
                    ptr::from_mut(&mut *request).cast(),
                )
            };
            trace!("hardware tag={context_type} version={major}.{minor} accepted={accepted}");
            if accepted {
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
            Api::Gl(req) => {
                gl::create::<retroflux_graphics::gl::GlContext>(_video, req, &self.request)
            }
            #[cfg(feature = "gles")]
            Api::Gles(req) => {
                gl::create::<retroflux_graphics::gles::GlesContext>(_video, req, &self.request)
            }
            #[cfg(feature = "vulkan")]
            Api::Vulkan(req) => vulkan::create(_video, req, _cb),
            #[cfg(not(all(feature = "gl", feature = "gles", feature = "vulkan")))]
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
    fn device(&self) -> Result<RefMut<'_, Box<dyn Device>>, GraphicsError> {
        if self.bridge.failed.load(Relaxed) {
            return Err("frontend callback failed".into());
        }
        RefMut::filter_map(self.bridge.hardware.borrow_mut(), |hw| {
            hw.as_mut()?.device.as_mut()
        })
        .map_err(|_| "hardware context not reset".into())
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
            .bridge
            .hardware
            .borrow()
            .as_ref()
            .is_none_or(|hw| hw.session != session)
        {
            return Err("hardware session mismatch".into());
        }
        if self.bridge.cb.video.is_none() {
            return Err("missing video refresh callback".into());
        }
        let generation = self.device()?.generation();
        self.bridge.interrupted.set(false);
        Ok(Some(generation))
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
        // The SDK learns the replacement generation only at prepare. Consume
        // the interrupted submission without drawing on an unreported device.
        if !self.bridge.interrupted.get() {
            self.device()?.render(picture, extent, invalidated)?;
        }
        self.pending = Some(extent);
        Ok(())
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        if self.pending.is_some() {
            return Err("renderer work after draw".into());
        }
        self.device()?.work(work)
    }

    fn finish(&mut self) -> Result<(), GraphicsError> {
        let (width, height) = self.pending.take().ok_or("missing hardware submission")?;
        // A reset can also retire an already drawn target before publication.
        if self.bridge.interrupted.get() {
            return Ok(());
        }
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
        if !self.bridge.interrupted.get()
            && let Ok(mut device) = self.device()
        {
            device.discard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::graphics::{GlRequirements, GlesRequirements, VkRequirements};

    #[test]
    fn desktop_gl_preferences_keep_driver_compatible_probes_in_declaration_order() {
        let gl = Api::Gl(GlRequirements::core(3, 3));
        let es2 = Api::Gles(GlesRequirements::new(GlesVersion::Es20));
        let es3 = Api::Gles(GlesRequirements::new(GlesVersion::Es30));
        let vk = Api::Vulkan(VkRequirements::GRAPHICS);
        let compute = Api::Vulkan(VkRequirements::GRAPHICS_COMPUTE);
        let probes = |preferred, flexible| {
            let mut candidates = vec![vk, es3, gl, compute, es2];
            apply_preference(&mut candidates, preferred, flexible);
            candidates
        };
        let legacy = sys::RETRO_HW_CONTEXT_OPENGL;
        let core = sys::RETRO_HW_CONTEXT_OPENGL_CORE;
        assert_eq!(probes(legacy, true), [es3, gl, es2, vk, compute]);
        assert_eq!(probes(core, true), [gl, es3, es2, vk, compute]);
        assert_eq!(probes(legacy, false), [es3, es2]);
        assert_eq!(probes(core, false), [gl, es3, es2]);
        assert_eq!(
            probes(sys::RETRO_HW_CONTEXT_OPENGLES2, true),
            [es2, vk, es3, gl, compute]
        );
    }
}
