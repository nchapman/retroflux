#![allow(unsafe_code)]

mod artwork;
use artwork::{Plan, Resident};

use std::mem::offset_of;
use std::rc::Rc;

use cosmic_text::SwashCache;
use glow::{HasContext, PixelUnpackData};

use super::{Quad, SIDE, prepare};
use crate::{Frame, Ui};

/// An OpenGL ES 2 overlay. Keep the same context current on this thread
/// during construction, drawing and drop. The renderer does not clear or swap.
pub struct GlesRenderer {
    gl: Rc<glow::Context>,
    program: glow::Program,
    buffer: glow::Buffer,
    texture: glow::Texture,
    extra: Option<glow::Texture>,
    resident: Resident,
    swash: SwashCache,
    vertices: Vec<Vertex>,
}

// ES 2 has neither instancing nor a vertex ID. Expand a bounded chunk of
// quads at a time, retaining both the upload scratch space and the VBO.
const CHUNK: usize = 1024;
const CORNERS: [[f32; 2]; 6] = [[0., 0.], [1., 0.], [0., 1.], [0., 1.], [1., 0.], [1., 1.]];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    quad: Quad,
    corner: [f32; 2],
}

const ATTRIBUTES: [(&str, i32, u32, usize); 8] = [
    ("bounds", 4, glow::FLOAT, offset_of!(Quad, bounds)),
    ("visible", 4, glow::FLOAT, offset_of!(Quad, visible)),
    ("viewport", 3, glow::FLOAT, offset_of!(Quad, viewport)),
    ("atlas", 4, glow::FLOAT, offset_of!(Quad, atlas)),
    ("radius", 1, glow::FLOAT, offset_of!(Quad, radius)),
    ("color", 4, glow::UNSIGNED_BYTE, offset_of!(Quad, color)),
    ("transform", 4, glow::FLOAT, offset_of!(Quad, transform)),
    ("corner", 2, glow::FLOAT, offset_of!(Vertex, corner)),
];

impl GlesRenderer {
    /// A function table alone cannot prove that a native context is current.
    ///
    /// ```compile_fail,E0133
    /// fn from_table(gl: std::rc::Rc<glow::Context>) {
    ///     let _ = retroflux_ui::GlesRenderer::new(gl);
    /// }
    /// ```
    ///
    /// # Safety
    /// The caller must keep the native context backing `gl` alive and current
    /// on this thread from construction through drop, including on error and
    /// unwind. Use GLES 2 default pixel unpack state and no pixel unpack buffer.
    /// Don't modify or delete this renderer's GL objects through other handles.
    pub unsafe fn new(gl: Rc<glow::Context>) -> Result<Self, String> {
        check(&gl, "before UI initialization")?;
        // SAFETY: The host keeps the context current. All names belong to
        // this context, and the texture is allocated without client data.
        unsafe {
            let program = gl.create_program()?;
            let buffer = link(&gl, program)
                .and_then(|()| gl.create_buffer())
                .inspect_err(|_| gl.delete_program(program))?;
            let texture = allocate(&gl).inspect_err(|_| {
                gl.delete_buffer(buffer);
                gl.delete_program(program);
            })?;
            let renderer = Self {
                gl,
                program,
                buffer,
                texture,
                extra: None,
                resident: Resident::default(),
                swash: SwashCache::new(),
                vertices: Vec::new(),
            };
            Ok(renderer)
        }
    }

    /// Paint over the default framebuffer using the frame's physical viewport.
    /// This is a final pass, not state preserving. It leaves the default
    /// framebuffer and UI viewport active; scissor, depth, stencil, cull and
    /// blend disabled; full color writes, additive straight-alpha blending
    /// parameters, UI attributes disabled, texture unit 0 active, and program,
    /// array buffer and texture unbound. Re-establish state before other passes.
    /// Blending uses the target's native transfer function (ordinary UNORM on
    /// Brick). A frame may use up to 16,384 primitives and four atlas pages.
    pub fn draw<M>(&mut self, ui: &mut Ui, frame: &Frame<M>) -> Result<(), String> {
        check(&self.gl, "before UI draw")?;
        // Bound CPU-side preparation too, not just the streaming vertex buffer.
        if frame.paint.len() > 16_384 {
            return Err("UI exceeds GLES primitive budget".into());
        }
        let mut prepared = prepare(&mut self.swash, ui, frame, Some(4), false)?;
        let plan = Plan::build(&mut prepared, &self.resident);
        if plan.as_ref().is_some_and(|p| p.second) && self.extra.is_none() {
            self.extra = Some(allocate(&self.gl)?);
        }
        if plan.is_none() && !prepared.images.is_empty() {
            // Preserve the original four-page budget and paint-order packing.
            drop(prepared);
            prepared = prepare(&mut self.swash, ui, frame, Some(4), true)?;
        }
        // Never reuse the old mapping after a partial upload or GL error.
        self.resident = Resident::default();
        let [width, height] = prepared.viewport.map(i32::try_from);
        let (Ok(width), Ok(height)) = (width, height) else {
            return Err("UI viewport exceeds GLES range".into());
        };
        let context = self.gl.clone();
        let gl = &context;
        // SAFETY: The owning context is current. Attribute offsets refer to
        // the bound VBO's repr(C) layout. Upload slices contain exactly the
        // indicated RGBA rows or vertices and live through each GL call.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, width, height);
            for test in [
                glow::SCISSOR_TEST,
                glow::DEPTH_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
            ] {
                gl.disable(test);
            }
            gl.color_mask(true, true, true, true);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func_separate(
                glow::SRC_ALPHA,
                glow::ONE_MINUS_SRC_ALPHA,
                glow::ONE,
                glow::ONE_MINUS_SRC_ALPHA,
            );
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffer));
            for (i, &(_, count, ty, offset)) in ATTRIBUTES.iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(
                    i as u32,
                    count,
                    ty,
                    ty == glow::UNSIGNED_BYTE,
                    size_of::<Vertex>() as i32,
                    offset as i32,
                );
            }
            let textures = [self.texture, self.extra.unwrap_or(self.texture)];
            if let Some(plan) = &plan {
                for upload in &plan.uploads {
                    let image = upload.image;
                    gl.bind_texture(glow::TEXTURE_2D, Some(textures[upload.page]));
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        upload.x as i32,
                        upload.y as i32,
                        image.width as i32,
                        image.height as i32,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        PixelUnpackData::Slice(Some(&image.pixels)),
                    );
                }
                gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            }
            for (atlas, range) in prepared.batches {
                if atlas.height > 0 {
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        0,
                        SIDE as i32,
                        atlas.height as i32,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        PixelUnpackData::Slice(Some(bytemuck::cast_slice(&atlas.pixels))),
                    );
                }
                if let Some(plan) = &plan {
                    for (page, run) in &plan.runs {
                        gl.bind_texture(glow::TEXTURE_2D, Some(textures[*page]));
                        self.draw_quads(&prepared.quads[run.clone()]);
                    }
                } else {
                    self.draw_quads(&prepared.quads[range]);
                }
            }
            for i in 0..ATTRIBUTES.len() {
                gl.disable_vertex_attrib_array(i as u32);
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
            gl.disable(glow::BLEND);
        }
        check(gl, "during UI draw")?;
        if let Some(plan) = plan {
            self.resident = plan.resident;
        }
        Ok(())
    }

    fn draw_quads(&mut self, quads: &[Quad]) {
        let gl = &self.gl;
        // SAFETY: Called only during draw with our buffer and attributes bound.
        unsafe {
            for chunk in quads.chunks(CHUNK) {
                self.vertices.clear();
                for &quad in chunk {
                    self.vertices
                        .extend(CORNERS.map(|corner| Vertex { quad, corner }));
                }
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    bytemuck::cast_slice(&self.vertices),
                    glow::STREAM_DRAW,
                );
                gl.draw_arrays(glow::TRIANGLES, 0, self.vertices.len() as i32);
            }
        }
    }
}

fn allocate(gl: &glow::Context) -> Result<glow::Texture, String> {
    // SAFETY: Called on the owning context; no client data is read.
    unsafe {
        let texture = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, filter, glow::NEAREST as i32);
        }
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA as i32,
            SIDE as i32,
            SIDE as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            PixelUnpackData::Slice(None),
        );
        gl.bind_texture(glow::TEXTURE_2D, None);
        check(gl, "allocating UI atlas").inspect_err(|_| gl.delete_texture(texture))?;
        Ok(texture)
    }
}

fn link(gl: &glow::Context, program: glow::Program) -> Result<(), String> {
    // SAFETY: Called with a fresh program on the current context. Attached
    // shaders remain alive after deletion until the program releases them.
    unsafe {
        for (stage, source) in [
            (glow::VERTEX_SHADER, include_str!("ui.vert")),
            (glow::FRAGMENT_SHADER, include_str!("ui.frag")),
        ] {
            let shader = gl.create_shader(stage)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                return Err(format!("UI shader compilation failed: {log}"));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        for (i, &(name, ..)) in ATTRIBUTES.iter().enumerate() {
            gl.bind_attrib_location(program, i as u32, name);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(format!(
                "UI program link failed: {}",
                gl.get_program_info_log(program)
            ));
        }
        Ok(())
    }
}

fn check(gl: &glow::Context, phase: &str) -> Result<(), String> {
    let mut errors = Vec::new();
    loop {
        // SAFETY: The host keeps the context current throughout new and draw.
        let code = unsafe { gl.get_error() };
        if code == glow::NO_ERROR {
            break;
        }
        errors.push(code);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!("GLES errors {phase}: {errors:#x?}"))
    }
}

impl Drop for GlesRenderer {
    fn drop(&mut self) {
        // SAFETY: The host keeps the owning context current through drop.
        unsafe {
            self.gl.delete_texture(self.texture);
            if let Some(texture) = self.extra {
                self.gl.delete_texture(texture);
            }
            self.gl.delete_buffer(self.buffer);
            self.gl.delete_program(self.program);
        }
    }
}
