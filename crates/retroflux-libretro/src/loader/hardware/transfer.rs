use retroflux_gpu::{Bridge, Frame, Output};

use super::{Gl, Hardware, Target, interop::Blitter};

#[cfg(test)]
mod tests;

pub(super) struct Transfer {
    output: Output,
    mailbox: Option<Mailbox>,
}

struct Mailbox {
    size: (u32, u32),
    blitter: Blitter,
    bridge: Bridge,
}

impl Hardware {
    pub(in crate::loader) fn connect(&mut self, output: Output) -> Result<(), String> {
        match self {
            Self::Gl(gl) if gl.embedded() => {
                Err("GLES uses readback or shared EGL textures".into())
            }
            Self::Gl(gl) if gl.transfer.is_none() => {
                gl.transfer = Some(Transfer {
                    output,
                    mailbox: None,
                });
                Ok(())
            }
            Self::Gl(_) => Err("display already connected".into()),
            Self::Vulkan { backend, .. } => backend.connect(output),
        }
    }

    pub(in crate::loader) fn render(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Option<Frame>, String> {
        if !self.fits(width, height) {
            return Err("invalid hardware frame size".into());
        }
        match self {
            Self::Vulkan {
                backend, request, ..
            } => backend.render(width, height, request.bottom_left_origin),
            Self::Gl(gl) => {
                let Some(transfer) = &mut gl.transfer else {
                    return Ok(None);
                };
                let target = gl.target.as_ref().ok_or("hardware frame before reset")?;
                if gl.egl.get_current_context() != Some(gl.context) {
                    return Err("invalid GL context".into());
                }
                let result = transfer.render(
                    target,
                    gl.egl.upcast().ok_or("desktop GL requires EGL 1.5")?,
                    (width, height),
                    gl.request.bottom_left_origin,
                );
                if result.is_err() && !target.lost.get() {
                    gl.disconnect();
                }
                result.map(Some)
            }
        }
    }
}

impl Gl {
    pub(super) fn disconnect(&mut self) {
        if let Some(mut transfer) = self.transfer.take()
            && let Some(target) = &self.target
        {
            transfer.clear(target);
        }
    }
}

impl Transfer {
    fn clear(&mut self, target: &Target) {
        if let Some(mailbox) = self.mailbox.take() {
            // SAFETY: Only called while the owning GL context is current.
            unsafe {
                mailbox.blitter.destroy(&target.gl);
            }
        }
    }

    fn render(
        &mut self,
        target: &Target,
        egl: &khronos_egl::DynamicInstance,
        size: (u32, u32),
        flip: bool,
    ) -> Result<Frame, String> {
        target.clear_errors()?;
        if self.mailbox.as_ref().is_none_or(|m| m.size != size) {
            self.clear(target);
            let (bridge, handles) = self.output.export_linear(size.0, size.1)?;
            // SAFETY: All three handles are from the same dedicated RGBA8
            // mailbox; Blitter verifies the GL driver and physical device.
            let blitter = unsafe {
                Blitter::new(
                    &target.gl,
                    egl,
                    size.0,
                    size.1,
                    handles.memory,
                    handles.allocation_size,
                    handles.ready,
                    handles.done,
                    handles.device_uuid,
                    handles.driver_uuid,
                )?
            };
            self.mailbox = Some(Mailbox {
                size,
                blitter,
                bridge,
            });
        }
        let mailbox = self.mailbox.as_mut().expect("mailbox initialized");
        // SAFETY: GL is current, dimensions fit the source and the mailbox
        // matches exactly. Only wait for done after a successful flushed blit.
        unsafe {
            mailbox.blitter.blit(&target.gl, target.framebuffer, flip)?;
            mailbox.bridge.receive(retroflux_gpu::ChannelOrder::Rgba)
        }
    }
}
