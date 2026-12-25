use std::rc::Rc;

use glow::{HasContext, PixelUnpackData};
use retroflux_video::Viewport;

pub(super) struct Texture {
    gl: Rc<glow::Context>,
    pub(super) id: glow::Texture,
    size: (u32, u32),
}

impl Texture {
    pub fn new(gl: Rc<glow::Context>) -> Result<Self, String> {
        // SAFETY: Current context, GL-owned storage. Clamp and nearest also
        // allow non-power-of-two images on unextended GLES 2.
        let id = unsafe {
            let id = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(id));
            for axis in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, axis, glow::CLAMP_TO_EDGE as i32);
            }
            for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, filter, glow::NEAREST as i32);
            }
            id
        };
        Ok(Self {
            gl,
            id,
            size: (0, 0),
        })
    }

    pub fn empty(&self) -> bool {
        self.size.0 == 0
    }
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    pub fn clear(&mut self) {
        self.size = (0, 0);
    }

    pub fn upload(&mut self, size: (u32, u32), rgba: &[u8]) -> Result<(), &'static str> {
        let (w, h) = size;
        if w == 0
            || h == 0
            || w.checked_mul(h)
                .and_then(|n| n.checked_mul(4))
                .map(|n| n as usize)
                != Some(rgba.len())
        {
            return Err("Invalid RGBA upload");
        }
        let data = PixelUnpackData::Slice(Some(rgba));
        let gl = &self.gl;
        // SAFETY: The byte count above matches the tightly packed RGBA8
        // rectangle; no pixel buffer is bound. Reuse storage at stable sizes.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.id));
            if size == self.size {
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    data,
                );
            } else {
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    w as i32,
                    h as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    data,
                );
                self.size = size;
            }
        }
        Ok(())
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: Screen drops this unique texture before its current context.
        unsafe { self.gl.delete_texture(self.id) }
    }
}

pub(super) struct Blitter {
    gl: Rc<glow::Context>,
    program: glow::Program,
    vertices: glow::Buffer,
    rows: glow::UniformLocation,
    direction: glow::UniformLocation,
}

impl Blitter {
    pub fn new(gl: Rc<glow::Context>) -> Result<Self, String> {
        // SAFETY: SDL keeps this context current. The compiler consumes the
        // shader text and GL copies all eight floats before returning.
        unsafe {
            let program = gl.create_program()?;
            let link = || {
                for (kind, source) in [
                    (glow::VERTEX_SHADER, include_str!("frame.vert")),
                    (glow::FRAGMENT_SHADER, include_str!("frame.frag")),
                ] {
                    let shader = gl.create_shader(kind)?;
                    gl.shader_source(shader, source);
                    gl.compile_shader(shader);
                    if !gl.get_shader_compile_status(shader) {
                        let log = gl.get_shader_info_log(shader);
                        gl.delete_shader(shader);
                        return Err(format!("Video shader: {log}"));
                    }
                    gl.attach_shader(program, shader);
                    gl.delete_shader(shader);
                }
                gl.bind_attrib_location(program, 0, "position");
                gl.link_program(program);
                if !gl.get_program_link_status(program) {
                    return Err(gl.get_program_info_log(program));
                }
                let rows = gl
                    .get_uniform_location(program, "rows")
                    .ok_or("Video shader missing rows")?;
                let direction = gl
                    .get_uniform_location(program, "direction")
                    .ok_or("Video shader missing direction")?;
                Ok((rows, direction, gl.create_buffer()?))
            };
            let (rows, direction, vertices) = link().inspect_err(|_| gl.delete_program(program))?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&[-1f32, -1., 1., -1., -1., 1., 1., 1.]),
                glow::STATIC_DRAW,
            );
            Ok(Self {
                gl,
                program,
                vertices,
                rows,
                direction,
            })
        }
    }

    pub fn draw(
        &self,
        texture: glow::Texture,
        rows: u32,
        height: u32,
        rect: Viewport,
        scanlines: bool,
        (rotation, bottom_left): (retroflux_video::Rotation, bool),
    ) {
        let gl = &self.gl;
        // SAFETY: All resources belong to the current context. Attribute 0
        // reads four tightly packed vec2 positions from the immutable VBO.
        unsafe {
            gl.viewport(
                rect.x as i32,
                (height - rect.y - rect.height) as i32,
                rect.width as i32,
                rect.height as i32,
            );
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.uniform_matrix_2_f32_slice(
                Some(&self.direction),
                false,
                &rotation.texture_matrix(bottom_left),
            );
            gl.uniform_2_f32(
                Some(&self.rows),
                if scanlines { rows as f32 } else { 0. },
                rotation.size((rect.width, rect.height)).1 as f32,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vertices));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.disable_vertex_attrib_array(0);
        }
    }
}

impl Drop for Blitter {
    fn drop(&mut self) {
        // SAFETY: Screen drops these unique objects while their context is current.
        unsafe {
            self.gl.delete_buffer(self.vertices);
            self.gl.delete_program(self.program);
        }
    }
}
