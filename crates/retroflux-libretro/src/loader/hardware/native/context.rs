//! Only the color renderbuffer crosses context boundaries. The contexts
//! share a device and EGL dispatch table, not framebuffer or drawing state.

use glow::HasContext;
use khronos_egl as egl;

use super::super::Egl;
use super::{Frame, Gl, Target, renderer::Renderer};

pub(super) struct Compositor {
    egl: &'static Egl,
    display: egl::Display,
    core: egl::Context,
    context: egl::Context,
    renderer: Option<Renderer>,
}

impl Drop for Compositor {
    fn drop(&mut self) {
        // Gl drops the core context first. Destroying the last context
        // releases the renderer's VAO, FBOs and remaining shared names.
        let _ = self.egl.destroy_context(self.display, self.context);
    }
}

impl Compositor {
    pub(super) fn new(gl: &Gl, config: egl::Config) -> Result<Self, String> {
        let egl = gl.egl;
        let attrs = [
            egl::CONTEXT_MAJOR_VERSION,
            3,
            egl::CONTEXT_MINOR_VERSION,
            3,
            egl::CONTEXT_OPENGL_PROFILE_MASK,
            egl::CONTEXT_OPENGL_CORE_PROFILE_BIT,
            egl::NONE,
        ];
        let previous = egl.query_api();
        egl.bind_api(egl::OPENGL_API).map_err(|e| e.to_string())?;
        let context = egl.create_context(gl.display, config, Some(gl.context), &attrs);
        let _ = egl.bind_api(previous);
        Ok(Self {
            egl,
            display: gl.display,
            core: gl.context,
            context: context.map_err(|e| format!("creating shared GL compositor: {e}"))?,
            renderer: None,
        })
    }

    pub(super) fn invalidate_frame(&mut self) {
        // Keep GL storage alive. The next retain also resets filtered_size.
        if let Some(renderer) = &mut self.renderer {
            renderer.frame = None;
        }
    }

    pub(super) fn run<T>(
        &mut self,
        target: &Target,
        surface: egl::Surface,
        frame: Option<Frame>,
        action: impl FnOnce(&mut Renderer) -> Result<T, String>,
    ) -> Result<T, String> {
        let gl = &target.gl;
        let switch = |context| {
            self.egl
                .make_current(self.display, Some(surface), Some(surface), Some(context))
                .map_err(|e| format!("switching GL context: {e}"))
        };
        // EGL's default context-release behavior flushes commands on each
        // switch. Server waits order only the shared read, never the CPU.
        let ready = frame.map(|_| fence(gl)).transpose()?;
        if let Err(error) = switch(self.context) {
            if let Some(ready) = ready {
                // SAFETY: A failed make_current leaves the core current.
                unsafe { gl.delete_sync(ready) };
            }
            return Err(error);
        }
        let mut released = None;
        let result = (|| {
            if let Some(ready) = ready {
                wait(gl, ready);
            }
            let renderer = match &mut self.renderer {
                Some(renderer) => renderer,
                slot => slot.insert(Renderer::new(gl, target.attachments[0])?),
            };
            if let Some(frame) = frame {
                let retained = renderer.retain(gl, frame);
                // The core may overwrite its color buffer as soon as the
                // copy completes, independently of the filters and swap.
                match fence(gl) {
                    Ok(done) => released = Some(done),
                    Err(error) => {
                        // SAFETY: Exceptional recovery only: don't return a
                        // renderbuffer that the compositor might still read.
                        unsafe { gl.finish() };
                        return Err(error);
                    }
                }
                retained?;
            }
            action(renderer)
        })();
        restore(result, switch(self.core), |restored| {
            if let Some(done) = released {
                if restored {
                    wait(gl, done);
                } else {
                    // SAFETY: Failed make_current leaves the compositor current.
                    // A server wait here wouldn't order a future core context.
                    unsafe {
                        gl.finish();
                        gl.delete_sync(done);
                    }
                }
            }
        })
    }
}

fn restore<T>(
    result: Result<T, String>,
    switched: Result<(), String>,
    release: impl FnOnce(bool),
) -> Result<T, String> {
    release(switched.is_ok());
    match (result, switched) {
        (Err(draw), Err(switch)) => Err(format!("{draw}; {switch}")),
        (_, Err(switch)) => Err(switch),
        (result, Ok(())) => result,
    }
}

#[test]
fn failed_context_restore_releases_fence_and_preserves_draw_error() {
    let mut released = false;
    let error = restore(
        Err::<(), _>("draw failed".into()),
        Err("restore failed".into()),
        |restored| released = !restored,
    )
    .unwrap_err();
    assert!(released);
    assert!(error.contains("draw failed") && error.contains("restore failed"));
}

fn fence(gl: &glow::Context) -> Result<glow::Fence, String> {
    // SAFETY: One of our two sharing desktop contexts is current.
    let sync = unsafe { gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)? };
    if sync.0.is_null() {
        return Err("cannot fence shared GL renderbuffer".into());
    }
    Ok(sync)
}

fn wait(gl: &glow::Context, sync: glow::Fence) {
    // SAFETY: Both desktop contexts share this live fence. Deletion is
    // deferred until the queued wait is complete.
    unsafe {
        gl.wait_sync(sync, 0, glow::TIMEOUT_IGNORED);
        gl.delete_sync(sync);
    }
}
