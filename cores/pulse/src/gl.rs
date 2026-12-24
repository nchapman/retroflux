use retroflux_graphics::gl::{
    GlContext, GlFrame,
    glow::{self, HasContext},
};
use retroflux_sdk::{GlRequirements, GraphicsError, Renderer};

use super::Bar;

// Two scissored clears require no persistent GPU resources or shader program.
pub(super) struct PulseGl;

impl Renderer<GlContext, Bar> for PulseGl {
    const REQUIREMENTS: GlRequirements = GlRequirements::core(3, 3);

    fn create(context: &GlContext) -> Result<Self, GraphicsError> {
        let version = context.gl().version();
        if (version.major, version.minor) < (3, 3) {
            return Err(format!("Pulse requires GL Core 3.3, got {version:?}").into());
        }
        Ok(Self)
    }

    fn render(&mut self, frame: GlFrame<'_>, bar: &Bar) -> Result<(), GraphicsError> {
        let gl = frame.gl();
        let (width, height) = frame.extent();
        let color = if bar.reverse {
            [1., 0., 0., 1.]
        } else {
            [0., 1., 0., 1.]
        };

        // SAFETY: The host made this context current and supplied a borrowed
        // draw target for the active extent. Both clears supply four floats.
        unsafe {
            let previous = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let mut bounds = [0; 4];
            gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut bounds);
            let [r, g, b, a] = gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK);

            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, frame.framebuffer());
            gl.color_mask_draw_buffer(0, true, true, true, true);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(0, 0, width as i32, height as i32);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0., 0., 0., 1.]);
            gl.scissor(bar.column as i32, 0, 1, height as i32);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &color);

            gl.scissor(bounds[0], bounds[1], bounds[2], bounds[3]);
            if !scissor {
                gl.disable(glow::SCISSOR_TEST);
            }
            gl.color_mask_draw_buffer(0, r, g, b, a);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, previous);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                return Err(format!("Pulse GL draw failed: {error:#x}").into());
            }
        }
        Ok(())
    }
}
