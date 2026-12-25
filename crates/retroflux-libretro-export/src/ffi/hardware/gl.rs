use std::any::Any;
use std::ffi::{CString, c_void};
use std::ptr;

use glow::HasContext;
use retroflux_core::graphics::{Backend, Driver, Generation, GraphicsError, RendererWork, Video};
#[cfg(feature = "gl")]
use retroflux_graphics::gl::{GlContext, glow};
#[cfg(feature = "gles")]
use retroflux_graphics::gles::GlesContext;
#[cfg(not(feature = "gl"))]
use retroflux_graphics::gles::glow;

use super::{Device, sys};

struct Gl<B: Backend> {
    driver: Driver<B>,
    framebuffer: unsafe extern "C" fn() -> usize,
    requirements: B::Requirements,
}

pub(super) trait FrontendGl: Backend + Sized {
    /// # Safety
    /// The frontend must keep this generation current and supply matching GL procedures.
    unsafe fn load_current(
        loader: impl FnMut(&str) -> *const c_void,
        requirements: Self::Requirements,
    ) -> Result<Self, GraphicsError>;
    fn target(&mut self, fbo: u32, requirements: Self::Requirements) -> Result<(), GraphicsError>;
}

pub(super) fn create<B: FrontendGl>(
    video: Video,
    requirements: B::Requirements,
    request: &sys::retro_hw_render_callback,
) -> Result<Box<dyn Device>, GraphicsError> {
    let framebuffer = request
        .get_current_framebuffer
        .ok_or("missing get_current_framebuffer")?;
    let resolve = request.get_proc_address.ok_or("missing get_proc_address")?;
    // SAFETY: called during reset with the frontend's matching context
    // current. Each proc query borrows a terminated name for this call.
    let context = unsafe {
        B::load_current(
            |name| {
                let name = CString::new(name).expect("GL symbol name");
                resolve(name.as_ptr()).map_or(ptr::null(), |proc| proc as *const _)
            },
            requirements,
        )?
    };
    let driver = Driver::create(video, context, B::api(requirements))?;
    Ok(Box::new(Gl {
        driver,
        framebuffer,
        requirements,
    }))
}

impl<B: FrontendGl> Device for Gl<B> {
    fn generation(&self) -> Generation {
        self.driver.generation()
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        self.driver.work(work)
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        // SAFETY: acquired for this fresh frame only; zero is the default FBO.
        let fbo = u32::try_from(unsafe { (self.framebuffer)() })?;
        self.driver.context_mut().target(fbo, self.requirements)?;
        self.driver.render(picture, extent, invalidated)
    }

    fn destroy(self: Box<Self>) -> Result<(), GraphicsError> {
        self.driver.destroy();
        Ok(())
    }
}

#[cfg(feature = "gl")]
impl FrontendGl for GlContext {
    unsafe fn load_current(
        loader: impl FnMut(&str) -> *const c_void,
        requirements: Self::Requirements,
    ) -> Result<Self, GraphicsError> {
        // SAFETY: the caller guarantees a current context and valid dispatch.
        let context = unsafe { Self::load(loader)? };
        let version = context.gl().version();
        if (version.major, version.minor) < (requirements.major.into(), requirements.minor.into()) {
            return Err(format!("insufficient GL version: {version:?}").into());
        }
        Ok(context)
    }

    fn target(&mut self, fbo: u32, requirements: Self::Requirements) -> Result<(), GraphicsError> {
        if requirements.depth || requirements.stencil {
            let gl = self.gl();
            // SAFETY: the supplied framebuffer is live in this current context.
            unsafe {
                gl.bind_framebuffer(
                    glow::DRAW_FRAMEBUFFER,
                    std::num::NonZeroU32::new(fbo).map(glow::NativeFramebuffer),
                );
                let attached = |default, named| {
                    gl.get_framebuffer_attachment_parameter_i32(
                        glow::DRAW_FRAMEBUFFER,
                        if fbo == 0 { default } else { named },
                        glow::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE,
                    ) != glow::NONE as i32
                };
                if !attached(glow::DEPTH, glow::DEPTH_ATTACHMENT)
                    || (requirements.stencil && !attached(glow::STENCIL, glow::STENCIL_ATTACHMENT))
                {
                    return Err("missing requested GL depth/stencil attachment".into());
                }
            }
        }
        self.set_framebuffer(fbo);
        Ok(())
    }
}

#[cfg(feature = "gles")]
impl FrontendGl for GlesContext {
    unsafe fn load_current(
        mut loader: impl FnMut(&str) -> *const c_void,
        requirements: Self::Requirements,
    ) -> Result<Self, GraphicsError> {
        for name in [
            "glBindFramebuffer",
            "glCheckFramebufferStatus",
            "glGetFramebufferAttachmentParameteriv",
        ] {
            if loader(name).is_null() {
                return Err(format!("GLES target: missing {name}").into());
            }
        }
        // SAFETY: the caller guarantees a current context and valid dispatch.
        // Acceptance is provisional: RetroArch 69a4f0e gl2.c:4033-4044 can
        // request ES 2 even for an explicit 3.1/3.2 declaration.
        unsafe { Self::load(loader, requirements) }
    }

    fn target(&mut self, fbo: u32, requirements: Self::Requirements) -> Result<(), GraphicsError> {
        let gl = self.gl();
        let target = if gl.version().major >= 3 {
            glow::DRAW_FRAMEBUFFER
        } else {
            glow::FRAMEBUFFER
        };
        // SAFETY: the frontend supplies the live draw target in this generation.
        // FRAMEBUFFER_BINDING aliases DRAW_FRAMEBUFFER_BINDING on ES 3.
        unsafe {
            gl.bind_framebuffer(
                target,
                std::num::NonZeroU32::new(fbo).map(glow::NativeFramebuffer),
            );
            if gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32 != fbo {
                return Err(format!("failed to bind GLES framebuffer {fbo}").into());
            }
            let status = gl.check_framebuffer_status(target);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("incomplete GLES framebuffer {fbo}: {status:#x}").into());
            }
            let attached = |slot| {
                gl.get_framebuffer_attachment_parameter_i32(
                    target,
                    slot,
                    glow::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE,
                ) != glow::NONE as i32
            };
            if fbo != 0 && !attached(glow::COLOR_ATTACHMENT0) {
                return Err("missing GLES color attachment".into());
            }
            // ES 2 forbids attachment queries on the default framebuffer.
            let present = |bits, slot| {
                if fbo == 0 {
                    gl.get_parameter_i32(bits) > 0
                } else {
                    attached(slot)
                }
            };
            if ((requirements.depth || requirements.stencil)
                && !present(glow::DEPTH_BITS, glow::DEPTH_ATTACHMENT))
                || (requirements.stencil && !present(glow::STENCIL_BITS, glow::STENCIL_ATTACHMENT))
            {
                return Err("missing requested GLES depth/stencil attachment".into());
            }
        }
        self.set_framebuffer(fbo);
        Ok(())
    }
}
