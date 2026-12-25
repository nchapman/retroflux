//! Tightly packed RGBA for offscreen delivery and explicit lease capture.
use std::sync::Arc;

use glow::HasContext;
use retroflux_video::GlesFrame;

use super::super::{PACK_INVERT_MESA, PACK_ROW_BYTES_APPLE, flip_rows};
use super::{Hardware, Target};

impl Target {
    pub(in crate::loader::hardware) fn read_gles(
        &self,
        framebuffer: glow::Framebuffer,
        width: u32,
        height: u32,
        pixels: &mut [u8],
    ) -> Result<(), &'static str> {
        self.clear_errors()?;
        let gl = &self.gl;
        let es3 = gl.version().major >= 3;
        let ext = gl.supported_extensions();
        let rows = es3 || ext.contains("GL_NV_pack_subimage");
        let pbo = es3
            || ext.contains("GL_NV_pixel_buffer_object")
            || ext.contains("GL_EXT_pixel_buffer_object");
        let (binding, point) = if es3 {
            (glow::READ_FRAMEBUFFER_BINDING, glow::READ_FRAMEBUFFER)
        } else {
            (glow::FRAMEBUFFER_BINDING, glow::FRAMEBUFFER)
        };
        if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err("invalid GLES capture size");
        }
        // SAFETY: Current context, live target and bounded dimensions. Enforce
        // tight rows and a CPU pointer before allowing the driver to write.
        unsafe {
            let old = gl.get_parameter_framebuffer(binding);
            gl.bind_framebuffer(point, Some(framebuffer));
            let read = es3.then(|| gl.get_parameter_i32(glow::READ_BUFFER));
            if es3 {
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
            let pack = pbo.then(|| gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING));
            if pbo {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
            let fields = [
                Some((glow::PACK_ALIGNMENT, 1)),
                rows.then_some((glow::PACK_ROW_LENGTH, 0)),
                rows.then_some((glow::PACK_SKIP_ROWS, 0)),
                rows.then_some((glow::PACK_SKIP_PIXELS, 0)),
                self.pack_row_bytes.then_some((PACK_ROW_BYTES_APPLE, 0)),
                self.pack_invert.then_some((PACK_INVERT_MESA, 0)),
            ];
            let saved = fields.map(|entry| {
                entry.map(|(field, value)| {
                    let previous = gl.get_parameter_i32(field);
                    gl.pixel_store_i32(field, value);
                    (field, previous)
                })
            });
            let ready = self.no_error()?;
            if ready {
                gl.read_pixels(
                    0,
                    0,
                    width as i32,
                    height as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(pixels)),
                );
            }
            for (field, value) in saved.into_iter().flatten() {
                gl.pixel_store_i32(field, value);
            }
            if let Some(pack) = pack {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, pack);
            }
            if let Some(read) = read {
                gl.read_buffer(read as u32);
            }
            gl.bind_framebuffer(point, old);
            if !self.no_error()? || !ready {
                return Err("GLES frame readback failed");
            }
        }
        Ok(())
    }
}

impl Hardware {
    pub(in crate::loader) fn capture_gles(&self, frame: &GlesFrame) -> Result<Vec<u8>, String> {
        let Self::Gl(owner) = self else {
            return Err("no GLES device".into());
        };
        let slots = owner
            .gles
            .as_ref()
            .and_then(|s| s.slots.as_ref())
            .ok_or("no GLES leases")?;
        // Names can repeat across share groups. Require the live lease, not
        // just an equal texture name, and trust only its allocated dimensions.
        if !slots
            .iter()
            .any(|(id, size)| Arc::ptr_eq(id, &frame.texture) && *size == frame.size)
        {
            return Err("not a live GLES frame from this device".into());
        }
        let _current = owner.bind().map_err(|e| e.to_string())?;
        let target = owner.target.as_ref().ok_or("no GLES target")?;
        let gl = &target.gl;
        let (width, height) = frame.size;
        let pitch = width as usize * 4;
        let mut pixels = vec![0; pitch * height as usize];
        target.clear_errors()?;
        // SAFETY: This lease pins the completed texture throughout the read.
        // The temporary framebuffer belongs to this current worker context.
        unsafe {
            let (binding, point) = if gl.version().major >= 3 {
                (glow::READ_FRAMEBUFFER_BINDING, glow::READ_FRAMEBUFFER)
            } else {
                (glow::FRAMEBUFFER_BINDING, glow::FRAMEBUFFER)
            };
            let old = gl.get_parameter_framebuffer(binding);
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(point, Some(fbo));
            gl.framebuffer_texture_2d(
                point,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(glow::NativeTexture(*frame.texture)),
                0,
            );
            let result = if gl.check_framebuffer_status(point) == glow::FRAMEBUFFER_COMPLETE
                && target.no_error()?
            {
                target.read_gles(fbo, width, height, &mut pixels)
            } else {
                Err("incomplete GLES capture target")
            };
            if !target.lost.get() {
                gl.bind_framebuffer(point, old);
                gl.delete_framebuffer(fbo);
            }
            result?;
        }
        if frame.bottom_left {
            flip_rows(&mut pixels, pitch);
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(pixels)
    }
}
