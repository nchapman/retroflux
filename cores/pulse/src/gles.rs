//! The display path stays ES 2.0. Only synchronous work on a discontinuity
//! exercises the selected tier, even when the device offers a newer version.
use retroflux_graphics::gles::{
    GlesContext, GlesFrame,
    glow::{self, HasContext},
};
use retroflux_sdk::{
    GlesRequirements, GlesVersion, GraphicsError, Renderer, RendererAccess, Renderers,
};

use super::Bar;

#[cfg(test)]
mod tests;

struct PulseGles<const TIER: u8>;

pub(super) const fn register(mut display: Renderers<Bar>) -> Renderers<Bar> {
    if cfg!(feature = "gles32") {
        display = display.with::<GlesContext, PulseGles<32>>();
    }
    if cfg!(feature = "gles31") {
        display = display.with::<GlesContext, PulseGles<31>>();
    }
    if cfg!(feature = "gles30") {
        display = display.with::<GlesContext, PulseGles<30>>();
    }
    if !cfg!(any(
        feature = "gles30",
        feature = "gles31",
        feature = "gles32"
    )) {
        display = display.with::<GlesContext, PulseGles<20>>();
    }
    display
}

pub(super) fn probe(access: &mut RendererAccess<'_, Bar>, word: u32) -> Result<u32, GraphicsError> {
    if let Some((_, context)) = access.get::<GlesContext, PulseGles<20>>() {
        image_probe(context.gl(), word, false)
    } else if let Some((_, context)) = access.get::<GlesContext, PulseGles<30>>() {
        buffer_probe(context.gl(), word, false)
    } else if let Some((_, context)) = access.get::<GlesContext, PulseGles<31>>() {
        buffer_probe(context.gl(), word, true)
    } else if let Some((_, context)) = access.get::<GlesContext, PulseGles<32>>() {
        image_probe(context.gl(), word, true)
    } else {
        Err("unknown Pulse renderer".into())
    }
}

impl<const TIER: u8> Renderer<GlesContext, Bar> for PulseGles<TIER> {
    const REQUIREMENTS: GlesRequirements = GlesRequirements::new(match TIER {
        20 => GlesVersion::Es20,
        30 => GlesVersion::Es30,
        31 => GlesVersion::Es31,
        32 => GlesVersion::Es32,
        _ => panic!("unsupported Pulse tier"),
    });

    fn create(context: &GlesContext) -> Result<Self, GraphicsError> {
        let actual = context.gl().version();
        let (major, minor) = Self::REQUIREMENTS.version.numbers();
        if !actual.is_embedded || (actual.major, actual.minor) < (major.into(), minor.into()) {
            return Err(format!("Pulse requires GLES {major}.{minor}, got {actual:?}").into());
        }
        eprintln!("Pulse GLES {major}.{minor}: actual {actual:?}");
        Ok(Self)
    }

    fn render(&mut self, frame: GlesFrame<'_>, bar: &Bar) -> Result<(), GraphicsError> {
        let gl = frame.gl();
        let (width, height) = frame.extent();
        with_target(gl, frame.framebuffer(), || {
            // SAFETY: Both scissored clears are within the borrowed active extent.
            unsafe {
                gl.scissor(0, 0, width as i32, height as i32);
                gl.clear_color(0., 0., 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.scissor(bar.column as i32, 0, 1, height as i32);
                let red = if bar.reverse { 1. } else { 0. };
                gl.clear_color(red, 1. - red, 0., 1.);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            Ok(())
        })
    }
}

fn check(gl: &glow::Context) -> Result<(), GraphicsError> {
    // SAFETY: Called only during live renderer hooks.
    let error = unsafe { gl.get_error() };
    if error != glow::NO_ERROR {
        return Err(format!("Pulse GLES error: {error:#x}").into());
    }
    Ok(())
}

fn with_target<T>(
    gl: &glow::Context,
    fbo: Option<glow::Framebuffer>,
    draw: impl FnOnce() -> Result<T, GraphicsError>,
) -> Result<T, GraphicsError> {
    // SAFETY: Current GLES context, live target and four-element state queries.
    // FRAMEBUFFER changes both bindings on newer contexts, including when a
    // newer device hosts the ES 2.0 registration.
    unsafe {
        let previous = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        let read = (gl.version().major >= 3)
            .then(|| gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING));
        let scissor = gl.is_enabled(glow::SCISSOR_TEST);
        let mut bounds = [0; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut bounds);
        let [r, g, b, a] = gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK);
        let mut color = [0.; 4];
        gl.get_parameter_f32_slice(glow::COLOR_CLEAR_VALUE, &mut color);
        gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
        gl.enable(glow::SCISSOR_TEST);
        gl.color_mask(true, true, true, true);
        let result = draw();
        gl.clear_color(color[0], color[1], color[2], color[3]);
        gl.color_mask(r, g, b, a);
        gl.scissor(bounds[0], bounds[1], bounds[2], bounds[3]);
        if !scissor {
            gl.disable(glow::SCISSOR_TEST);
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, previous);
        if let Some(read) = read {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
        }
        let restored = check(gl);
        let value = result?;
        restored?;
        Ok(value)
    }
}

// RGBA4 is required even on ES 2. Encode eight nibbles into two private
// pixels. ES 3.2 must also copy them to a disjoint region before readback.
fn image_probe(gl: &glow::Context, word: u32, copy: bool) -> Result<u32, GraphicsError> {
    // SAFETY: All names belong to this current context. Both allocations
    // are released after the last use, including on incomplete framebuffers.
    unsafe {
        let fbo = gl.create_framebuffer()?;
        let result = with_target(gl, Some(fbo), || {
            let previous = gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING);
            let image = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(image));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA4, 4, 1);
            gl.bind_renderbuffer(glow::RENDERBUFFER, previous);
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(image),
            );
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_renderbuffer(image);
                return Err("Pulse GLES probe framebuffer incomplete".into());
            }
            let dither = gl.is_enabled(glow::DITHER);
            gl.disable(glow::DITHER);
            for x in 0..2 {
                let channel = |i| ((word >> (x * 16 + i * 4)) & 15u32) as f32 / 15.;
                gl.scissor(x, 0, 1, 1);
                gl.clear_color(channel(0), channel(1), channel(2), channel(3));
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            if dither {
                gl.enable(glow::DITHER);
            }
            if copy {
                // glow types the name as Texture even for RENDERBUFFER targets.
                let name = glow::NativeTexture(image.0);
                gl.copy_image_sub_data(
                    name,
                    glow::RENDERBUFFER,
                    0,
                    0,
                    0,
                    0,
                    name,
                    glow::RENDERBUFFER,
                    0,
                    2,
                    0,
                    0,
                    2,
                    1,
                    1,
                );
            }
            let result = read_pair(gl, if copy { 2 } else { 0 });
            gl.delete_renderbuffer(image);
            result
        });
        gl.delete_framebuffer(fbo);
        result
    }
}

fn read_pair(gl: &glow::Context, x: i32) -> Result<u32, GraphicsError> {
    let mut bytes = [0; 8];
    let es3 = gl.version().major >= 3;
    let ext = gl.supported_extensions();
    let rows = es3 || ext.contains("GL_NV_pack_subimage");
    let pbo = es3
        || ext.contains("GL_NV_pixel_buffer_object")
        || ext.contains("GL_EXT_pixel_buffer_object");
    // SAFETY: One eight-byte row fits every legal alignment. Isolate offsets
    // and pack buffers even when exposed as independent ES 2 extensions.
    unsafe {
        let offsets = [
            glow::PACK_ROW_LENGTH,
            glow::PACK_SKIP_ROWS,
            glow::PACK_SKIP_PIXELS,
        ];
        let buffer = pbo.then(|| {
            let buffer = gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            buffer
        });
        let skips = rows.then(|| {
            let skips = offsets.map(|key| gl.get_parameter_i32(key));
            for key in offsets {
                gl.pixel_store_i32(key, 0);
            }
            skips
        });
        let ready = check(gl);
        if ready.is_ok() {
            gl.read_pixels(
                x,
                0,
                2,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut bytes)),
            );
        }
        if let Some(skips) = skips {
            for (key, value) in offsets.into_iter().zip(skips) {
                gl.pixel_store_i32(key, value);
            }
        }
        if let Some(buffer) = buffer {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, buffer);
        }
        ready?;
    }
    Ok(bytes
        .into_iter()
        .rev()
        .fold(0, |word, byte| (word << 4) | u32::from(byte >> 4)))
}

// ES 3.0 copies between disjoint buffer ranges. ES 3.1 instead requires a
// compute invocation to transform the first word into the second.
fn buffer_probe(gl: &glow::Context, word: u32, compute: bool) -> Result<u32, GraphicsError> {
    let target = glow::COPY_WRITE_BUFFER;
    let mut data = [0; 8];
    data[..4].copy_from_slice(&word.to_ne_bytes());
    // SAFETY: Current ES 3 context. Only map the destination after the copy
    // or compute barrier; copy out the four bytes before unmapping.
    unsafe {
        let previous = gl.get_parameter_buffer(glow::COPY_WRITE_BUFFER_BINDING);
        let buffer = gl.create_buffer()?;
        gl.bind_buffer(target, Some(buffer));
        gl.buffer_data_u8_slice(target, &data, glow::STREAM_READ);
        let result = (|| {
            if compute {
                dispatch(gl, buffer)?;
            } else {
                gl.copy_buffer_sub_data(target, target, 0, 4, 4);
            }
            let ptr = gl.map_buffer_range(target, 4, 4, glow::MAP_READ_BIT);
            if ptr.is_null() {
                return Err("Pulse GLES probe map failed".into());
            }
            let value = ptr.cast::<u32>().read_unaligned();
            gl.unmap_buffer(target);
            Ok(if compute { !value } else { value })
        })();
        gl.bind_buffer(target, previous);
        gl.delete_buffer(buffer);
        check(gl)?;
        result
    }
}

fn dispatch(gl: &glow::Context, buffer: glow::Buffer) -> Result<(), GraphicsError> {
    const SOURCE: &str = "#version 310 es
        layout(local_size_x = 1) in;
        layout(std430, binding = 0) buffer Data { uint src; uint dst; };
        void main() { dst = ~src; }";
    // SAFETY: Current ES 3.1 context and eight bytes of std430 storage for
    // one invocation. Retire the linked program and restore both bindings.
    unsafe {
        let shader = gl.create_shader(glow::COMPUTE_SHADER)?;
        gl.shader_source(shader, SOURCE);
        gl.compile_shader(shader);
        let result = if gl.get_shader_compile_status(shader) {
            gl.create_program()
        } else {
            Err(gl.get_shader_info_log(shader))
        };
        if let Ok(program) = result {
            gl.attach_shader(program, shader);
        }
        gl.delete_shader(shader);
        let program = result?;
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Pulse GLES compute link: {log}").into());
        }
        let previous = gl.get_parameter_program(glow::CURRENT_PROGRAM);
        let target = glow::SHADER_STORAGE_BUFFER;
        let binding = gl.get_parameter_buffer(glow::SHADER_STORAGE_BUFFER_BINDING);
        let indexed = gl.get_parameter_indexed_i32(glow::SHADER_STORAGE_BUFFER_BINDING, 0);
        let indexed = std::num::NonZeroU32::new(indexed as u32).map(glow::NativeBuffer);
        let offset = gl.get_parameter_indexed_i32(glow::SHADER_STORAGE_BUFFER_START, 0);
        let size = gl.get_parameter_indexed_i32(glow::SHADER_STORAGE_BUFFER_SIZE, 0);
        gl.use_program(Some(program));
        gl.bind_buffer_base(target, 0, Some(buffer));
        gl.dispatch_compute(1, 1, 1);
        gl.memory_barrier(glow::BUFFER_UPDATE_BARRIER_BIT);
        if size > 0 {
            gl.bind_buffer_range(target, 0, indexed, offset, size);
        } else {
            gl.bind_buffer_base(target, 0, indexed);
        }
        gl.bind_buffer(target, binding);
        gl.use_program(previous);
        gl.delete_program(program);
        Ok(())
    }
}
