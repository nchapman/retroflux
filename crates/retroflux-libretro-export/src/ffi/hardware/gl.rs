use std::any::Any;
use std::ffi::CString;
use std::ptr;

use retroflux_core::graphics::{
    Api, Driver, Generation, GlRequirements, GraphicsError, RendererWork, Video,
};
use retroflux_graphics::gl::{
    GlContext,
    glow::{self, HasContext},
};

use super::{Device, sys};

struct Gl {
    driver: Driver<GlContext>,
    framebuffer: unsafe extern "C" fn() -> usize,
    requirements: GlRequirements,
}

pub(super) fn create(
    video: Video,
    requirements: GlRequirements,
    request: &sys::retro_hw_render_callback,
) -> Result<Box<dyn Device>, GraphicsError> {
    let framebuffer = request
        .get_current_framebuffer
        .ok_or("missing get_current_framebuffer")?;
    let resolve = request.get_proc_address.ok_or("missing get_proc_address")?;
    // SAFETY: called during reset with the frontend's matching context
    // current. Each proc query borrows a terminated name for this call.
    let context = unsafe {
        GlContext::load(|name| {
            let name = CString::new(name).expect("GL symbol name");
            resolve(name.as_ptr()).map_or(ptr::null(), |proc| proc as *const _)
        })?
    };
    let version = context.gl().version();
    if (version.major, version.minor) < (requirements.major.into(), requirements.minor.into()) {
        return Err(format!("insufficient GL version: {version:?}").into());
    }
    let driver = Driver::create(video, context, Api::Gl(requirements))?;
    Ok(Box::new(Gl {
        driver,
        framebuffer,
        requirements,
    }))
}

impl Device for Gl {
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
        if self.requirements.depth || self.requirements.stencil {
            let gl = self.driver.context().gl();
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
                    || (self.requirements.stencil
                        && !attached(glow::STENCIL, glow::STENCIL_ATTACHMENT))
                {
                    return Err("missing requested GL depth/stencil attachment".into());
                }
            }
        }
        self.driver.context_mut().set_framebuffer(fbo);
        self.driver.render(picture, extent, invalidated)
    }

    fn destroy(self: Box<Self>) -> Result<(), GraphicsError> {
        self.driver.destroy();
        Ok(())
    }
}
