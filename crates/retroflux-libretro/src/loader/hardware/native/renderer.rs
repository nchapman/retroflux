use std::sync::Arc;

use glow::HasContext;

use super::{Frame, Rect, Size, dimensions, shader};
use crate::loader::native::{Capture, NativeComposition, NativeOverlay, ViewportLimits, effect};

struct Image {
    texture: glow::Texture,
    size: Size,
}

impl Image {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: Private current context; all textures use unit zero, no mipmaps.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, filter, glow::NEAREST as i32);
            }
            Ok(Self {
                texture,
                size: (0, 0),
            })
        }
    }

    fn resize(&mut self, gl: &glow::Context, size: Size) -> Result<(), String> {
        if size == self.size {
            return Ok(());
        }
        // A zero-sized level releases unused scratch/overlay storage while
        // keeping its texture name and sampler parameters for the next use.
        let (w, h) = if size == (0, 0) {
            (0, 0)
        } else {
            dimensions(size)?
        };
        // SAFETY: Private context, no PBO or host pointer. Allocate exactly
        // the active rectangle so textureDimensions agrees with the frame.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        check(gl, "allocating GL composition texture")?;
        self.size = size;
        Ok(())
    }

    fn attach(&self, gl: &glow::Context, fbo: glow::Framebuffer) -> Result<(), String> {
        // SAFETY: This framebuffer and level zero belong to the compositor.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(self.texture),
                0,
            );
            if gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("incomplete GL composition target".into());
            }
        }
        Ok(())
    }
}

pub(super) struct Renderer {
    pub(super) limits: ViewportLimits,
    source: glow::Framebuffer,
    output: glow::Framebuffer,
    retained: Image,
    pub(super) frame: Option<Frame>,
    nearest: glow::Program,
    coverage: Option<(glow::Program, glow::Sampler)>,
    effects: Arc<[String]>,
    programs: Vec<glow::Program>,
    scratch: [Image; 2],
    filtered_size: Option<Size>,
    overlay: Image,
    uploaded: Option<Arc<NativeOverlay>>,
}

impl Renderer {
    pub(super) fn new(gl: &glow::Context, color: glow::Renderbuffer) -> Result<Self, String> {
        // SAFETY: This fresh context shares the core's renderbuffer but
        // creates its own FBO and VAO. All other GL state is private.
        unsafe {
            let source = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(source));
            gl.framebuffer_renderbuffer(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(color),
            );
            if gl.check_framebuffer_status(glow::READ_FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("incomplete shared GL source".into());
            }
            gl.bind_vertex_array(Some(gl.create_vertex_array()?));
            gl.disable(glow::DITHER);
            gl.clear_color(0., 0., 0., 1.);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            let mut max_viewport = [0; 2];
            gl.get_parameter_i32_slice(glow::MAX_VIEWPORT_DIMS, &mut max_viewport);
            let output = max_viewport.map(|n| n as u32);
            let texture = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) as u32;
            let coverage = if let Some(program) =
                effect::optional_coverage(shader::coverage(gl)).map_err(|e| e.to_string())?
            {
                let linear = gl.create_sampler()?;
                for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.sampler_parameter_i32(linear, filter, glow::LINEAR as i32);
                }
                for wrap in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                    gl.sampler_parameter_i32(linear, wrap, glow::CLAMP_TO_EDGE as i32);
                }
                Some((program, linear))
            } else {
                None
            };
            let renderer = Self {
                limits: ViewportLimits {
                    output,
                    intermediate: output.map(|n| n.min(texture)),
                },
                source,
                output: gl.create_framebuffer()?,
                retained: Image::new(gl)?,
                frame: None,
                nearest: shader::program(gl, shader::NEAREST, false).map_err(|e| e.to_string())?,
                coverage,
                effects: Arc::default(),
                programs: Vec::new(),
                scratch: [Image::new(gl)?, Image::new(gl)?],
                filtered_size: None,
                overlay: Image::new(gl)?,
                uploaded: None,
            };
            check(gl, "initializing GL compositor")?;
            Ok(renderer)
        }
    }

    pub(super) fn retain(&mut self, gl: &glow::Context, frame: Frame) -> Result<(), String> {
        let (w, h) = dimensions(frame.size)?;
        self.retained.resize(gl, frame.size)?;
        self.frame = None;
        self.filtered_size = None;
        self.retained.attach(gl, self.output)?;
        let (y0, y1) = if frame.bottom_left { (h, 0) } else { (0, h) };
        // SAFETY: The core's writes are fenced. Rebinding the read FBO
        // makes those updates visible in this context. Blits ignore write
        // masks, so initialize just alpha separately, never the core image.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.source));
            gl.blit_framebuffer(
                0,
                y0,
                w,
                y1,
                0,
                0,
                w,
                h,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.color_mask(false, false, false, true);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.color_mask(true, true, true, true);
        }
        check(gl, "retaining GL frame")?;
        self.frame = Some(frame);
        Ok(())
    }

    pub(super) fn capture(&self, gl: &glow::Context) -> Result<Option<Capture>, String> {
        let Some(Frame { size: (w, h), .. }) = self.frame else {
            return Ok(None);
        };
        self.retained.attach(gl, self.output)?;
        let mut rgba = vec![0; w as usize * h as usize * 4];
        // SAFETY: Only validated active frame sizes reach retain. Private
        // context has default tight RGBA packing and no pixel pack buffer.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.output));
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut rgba)),
            );
        }
        check(gl, "reading retained GL frame")?;
        Ok(Some((w, h, rgba)))
    }

    fn set_effects(
        &mut self,
        gl: &glow::Context,
        effects: &Arc<[String]>,
    ) -> Result<(), effect::Error> {
        if Arc::ptr_eq(&self.effects, effects) || self.effects == *effects {
            return Ok(());
        }
        let mut programs = Vec::with_capacity(effects.len());
        for (i, effect) in effects.iter().enumerate() {
            match shader::program(gl, effect, i + 1 < effects.len()) {
                Ok(program) => programs.push(program),
                Err(error) => {
                    delete_programs(gl, programs);
                    // A failed status accompanied by a GL error (e.g. OOM)
                    // is not an optional shader rejection.
                    check(gl, "compiling GL effects").map_err(effect::Error::Device)?;
                    return Err(error.pass(i));
                }
            }
        }
        delete_programs(gl, std::mem::replace(&mut self.programs, programs));
        self.effects = effects.clone();
        self.filtered_size = None;
        for image in self
            .scratch
            .iter_mut()
            .skip(effects.len().saturating_sub(1))
        {
            image.resize(gl, (0, 0)).map_err(effect::Error::Device)?;
        }
        Ok(())
    }

    pub(super) fn draw(
        &mut self,
        gl: &glow::Context,
        size: Size,
        viewport: Option<Rect>,
        rotation: retroflux_video::Rotation,
        composition: &NativeComposition,
    ) -> Result<bool, String> {
        let rejected = if viewport.is_some() {
            let ((), rejected) =
                effect::install(&composition.effects, |chain| self.set_effects(gl, chain))?;
            rejected
        } else {
            false
        };
        // SAFETY: Only the private context draws into the current EGL
        // backbuffer. Offscreen passes alternate, never sampling the target.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.clear(glow::COLOR_BUFFER_BIT);
            if let Some((x, y, w, h)) = viewport {
                // GL silently clamps oversized viewports, distorting a crop.
                let (width, height) = dimensions((w, h))?;
                if w > self.limits.output[0] || h > self.limits.output[1] {
                    return Err("unsupported GL viewport dimensions".into());
                }
                let filtered = rotation.size((w, h));
                let mut input = self.retained.texture;
                let (&last, intermediate) =
                    self.programs.split_last().unwrap_or((&self.nearest, &[]));
                for (i, &program) in intermediate.iter().enumerate() {
                    let target = &mut self.scratch[i % 2];
                    // Menu-only redraws can reuse the previous offscreen result.
                    if self.filtered_size != Some(filtered) {
                        self.filtered_size = None;
                        target.resize(gl, filtered)?;
                        target.attach(gl, self.output)?;
                        gl.viewport(0, 0, filtered.0 as i32, filtered.1 as i32);
                        gl.clear(glow::COLOR_BUFFER_BIT);
                        triangle(gl, program, input, Default::default());
                    }
                    input = target.texture;
                }
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                // Keep the full picture and let the drawable clip it. GL counts
                // from the bottom, so odd crops need not have the same origin.
                let bottom = size.1 as i32 - height - y;
                gl.viewport(x, bottom, width, height);
                // Decide after installing effects: a rejected chain also draws stock.
                if let Some((program, linear)) = self.coverage
                    && self.programs.is_empty()
                    && retroflux_video::frame_shader::fractional(self.retained.size, filtered)
                {
                    gl.bind_sampler(0, Some(linear));
                    triangle(gl, program, input, rotation);
                    gl.bind_sampler(0, None);
                } else {
                    triangle(gl, last, input, rotation);
                }
            }
        }
        if let Some(overlay) = &composition.overlay {
            self.draw_overlay(gl, size, overlay)?;
        } else {
            self.uploaded = None;
            self.overlay.resize(gl, (0, 0))?;
        }
        check(gl, "drawing GL composition")?;
        self.filtered_size = viewport.map(|(_, _, w, h)| rotation.size((w, h)));
        Ok(rejected)
    }

    fn draw_overlay(
        &mut self,
        gl: &glow::Context,
        size: Size,
        overlay: &Arc<NativeOverlay>,
    ) -> Result<(), String> {
        let (x, y, w, h) = overlay.rect;
        if x >= size.0 || y >= size.1 {
            return Ok(());
        }
        let (width, height) = dimensions((w, h))?;
        if self
            .uploaded
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, overlay))
        {
            self.uploaded = None;
            self.overlay.resize(gl, (w, h))?;
            // SAFETY: NativeOverlay validates the exact RGBA byte count.
            // This context uses default unpack state and no PBO.
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.overlay.texture));
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&overlay.rgba)),
                );
            }
            check(gl, "uploading GL overlay")?;
            self.uploaded = Some(overlay.clone());
        }
        // SAFETY: A viewport extending past the right or bottom edge is
        // clipped by framebuffer bounds without rescaling a stale overlay.
        unsafe {
            gl.viewport(x as i32, (size.1 - y) as i32 - height, width, height);
            gl.enable(glow::BLEND);
            triangle(gl, self.nearest, self.overlay.texture, Default::default());
            gl.disable(glow::BLEND);
        }
        Ok(())
    }
}

fn triangle(
    gl: &glow::Context,
    program: glow::Program,
    input: glow::Texture,
    rotation: retroflux_video::Rotation,
) {
    // SAFETY: Private context with a bound VAO. The shared vertex shader
    // generates all three vertices from gl_VertexID.
    unsafe {
        gl.use_program(Some(program));
        gl.bind_texture(glow::TEXTURE_2D, Some(input));
        gl.draw_arrays(glow::TRIANGLES, rotation.first_vertex() as i32, 3);
    }
}

fn delete_programs(gl: &glow::Context, programs: Vec<glow::Program>) {
    for program in programs {
        // SAFETY: Only retired compositor programs are passed here.
        unsafe { gl.delete_program(program) };
    }
}

fn check(gl: &glow::Context, operation: &str) -> Result<(), String> {
    // SAFETY: Only checks the current compositor context, not core errors.
    let error = unsafe { gl.get_error() };
    if error != glow::NO_ERROR {
        return Err(format!("{operation}: GL error 0x{error:x}"));
    }
    Ok(())
}
