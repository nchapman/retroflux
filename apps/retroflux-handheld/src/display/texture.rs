#[path = "coverage.rs"]
mod coverage;

use std::rc::Rc;

use glow::{HasContext, PixelUnpackData};
use retroflux_video::{SoftwareImage, Viewport};

pub(super) struct Texture {
    gl: Rc<glow::Context>,
    pub(super) id: glow::Texture,
    size: (u32, u32),
    format: u32,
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
            format: glow::RGBA,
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

    pub fn upload(&mut self, size: (u32, u32), image: SoftwareImage<'_>) -> Result<(), String> {
        let (w, h) = size;
        let (format, ty, count, bytes) = match image {
            SoftwareImage::Rgb565(pixels) => (
                glow::RGB,
                glow::UNSIGNED_SHORT_5_6_5,
                pixels.len(),
                pixels.as_flattened(),
            ),
            SoftwareImage::Rgba(pixels) => (
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                pixels.len(),
                pixels.as_flattened(),
            ),
        };
        if w == 0 || h == 0 || w.checked_mul(h).map(|n| n as usize) != Some(count) {
            return Err("Invalid video upload".into());
        }
        let data = PixelUnpackData::Slice(Some(bytes));
        let gl = &self.gl;
        // Only odd RGB565 rows need a non-default unpack alignment. Leave
        // the default in place for subsequent game and UI uploads.
        let halfword_rows = format == glow::RGB && !w.is_multiple_of(2);
        // SAFETY: The typed pixel count matches the tightly packed rectangle;
        // no pixel buffer is bound. Storage must match both size and format.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.id));
            if halfword_rows {
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 2);
            }
            if size == self.size && format == self.format {
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    format,
                    ty,
                    data,
                );
            } else {
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    format as i32,
                    w as i32,
                    h as i32,
                    0,
                    format,
                    ty,
                    data,
                );
            }
            if halfword_rows {
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            }
        }
        if let Err(error) = super::check_gl(gl, "during video texture upload") {
            self.clear();
            return Err(error);
        }
        self.size = size;
        self.format = format;
        Ok(())
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: Screen drops this unique texture before its current context.
        unsafe { self.gl.delete_texture(self.id) }
    }
}

struct Shader<'a> {
    gl: &'a glow::Context,
    id: glow::Shader,
}

impl<'a> Shader<'a> {
    fn compile(gl: &'a glow::Context, kind: u32, source: &str) -> Result<Self, String> {
        // SAFETY: SDL keeps this context current. GL copies the source text.
        unsafe {
            let shader = Self {
                gl,
                id: gl.create_shader(kind)?,
            };
            gl.shader_source(shader.id, source);
            gl.compile_shader(shader.id);
            if !gl.get_shader_compile_status(shader.id) {
                return Err(format!(
                    "Video shader: {}",
                    gl.get_shader_info_log(shader.id)
                ));
            }
            Ok(shader)
        }
    }
}

impl Drop for Shader<'_> {
    fn drop(&mut self) {
        // SAFETY: Compilation and linking run entirely on the current context.
        unsafe { self.gl.delete_shader(self.id) }
    }
}

struct Program {
    gl: Rc<glow::Context>,
    id: glow::Program,
    direction: glow::UniformLocation,
    grid: Option<glow::UniformLocation>,
}

impl Program {
    fn link(gl: &Rc<glow::Context>, fragment: &str) -> Result<Self, String> {
        let vertex = Shader::compile(gl, glow::VERTEX_SHADER, include_str!("frame.vert"))?;
        let fragment = Shader::compile(gl, glow::FRAGMENT_SHADER, fragment)?;
        // SAFETY: Both shaders belong to this current context and live through link.
        unsafe {
            let id = gl.create_program()?;
            gl.attach_shader(id, vertex.id);
            gl.attach_shader(id, fragment.id);
            gl.bind_attrib_location(id, 0, "position");
            gl.link_program(id);
            gl.detach_shader(id, vertex.id);
            gl.detach_shader(id, fragment.id);
            if !gl.get_program_link_status(id) {
                let log = gl.get_program_info_log(id);
                gl.delete_program(id);
                return Err(format!("Video program: {log}"));
            }
            let Some(direction) = gl.get_uniform_location(id, "direction") else {
                gl.delete_program(id);
                return Err("Video shader missing direction".into());
            };
            if let Some(unit) = gl.get_uniform_location(id, "coordinates") {
                gl.use_program(Some(id));
                gl.uniform_1_i32(Some(&unit), 1);
                gl.use_program(None);
            }
            Ok(Self {
                gl: gl.clone(),
                id,
                direction,
                grid: gl.get_uniform_location(id, "grid"),
            })
        }
    }

    fn grid(&self, [x, y, z, w]: [f32; 4]) {
        // SAFETY: The uniform belongs to this linked coverage program.
        unsafe {
            self.gl.use_program(Some(self.id));
            self.gl.uniform_4_f32(self.grid.as_ref(), x, y, z, w);
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // SAFETY: Screen drops this program before releasing the current context.
        unsafe { self.gl.delete_program(self.id) }
    }
}

pub(super) struct Blitter {
    gl: Rc<glow::Context>,
    nearest: Program,
    coverage: Option<coverage::Coverage>,
    vertices: glow::Buffer,
}

impl Blitter {
    pub fn new(gl: Rc<glow::Context>) -> Result<Self, String> {
        Self::with_coverage_shader(gl, include_str!("coverage.frag"))
    }

    pub(super) fn with_coverage_shader(
        gl: Rc<glow::Context>,
        fragment: &str,
    ) -> Result<Self, String> {
        let nearest = Program::link(&gl, include_str!("frame.frag"))?;
        let coverage = coverage::Coverage::new(&gl, fragment)
            .inspect_err(|error| eprintln!("GLES: {error}; using nearest scaling"))
            .ok();
        // SAFETY: Current context, linked program. GL copies all eight floats.
        unsafe {
            let vertices = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            // Start at the top left, like RetroArch gl2's vertexes_flipped.
            // Interpolating from the bottom rounded exact nearest-sample ties
            // down a row at fractional scales on Mali-G31.
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&[-1f32, 1., 1., 1., -1., -1., 1., -1.]),
                glow::STATIC_DRAW,
            );
            Ok(Self {
                gl,
                nearest,
                coverage,
                vertices,
            })
        }
    }

    pub fn draw(
        &mut self,
        texture: glow::Texture,
        source: (u32, u32),
        height: u32,
        rect: Viewport,
        (rotation, bottom_left): (retroflux_video::Rotation, bool),
    ) -> Result<(), String> {
        let gl = &self.gl;
        let extent = rotation.size((rect.width, rect.height));
        let (program, filter) = if let Some(coverage) = &mut self.coverage
            && retroflux_video::frame_shader::fractional(source, extent)
        {
            (coverage.prepare(source, extent)?, glow::LINEAR)
        } else {
            (&self.nearest, glow::NEAREST)
        };
        // SAFETY: All resources belong to the current context. Attribute 0
        // reads four tightly packed vec2 positions from the immutable VBO.
        unsafe {
            gl.viewport(
                rect.x,
                height as i32 - rect.y - rect.height as i32,
                rect.width as i32,
                rect.height as i32,
            );
            gl.use_program(Some(program.id));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            // A retained texture can change scale without another upload.
            // Shared textures are only bound and sampled during their lease.
            for parameter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, filter as i32);
            }
            gl.uniform_matrix_2_f32_slice(
                Some(&program.direction),
                false,
                &rotation.texture_matrix(bottom_left),
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vertices));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.disable_vertex_attrib_array(0);
        }
        Ok(())
    }
}

impl Drop for Blitter {
    fn drop(&mut self) {
        // SAFETY: Screen drops this buffer while its context is current.
        unsafe {
            self.gl.delete_buffer(self.vertices);
        }
    }
}
