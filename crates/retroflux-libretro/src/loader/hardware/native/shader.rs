//! Lower the same viewport effects as the other presenters. The sole
//! sampler2D uniform defaults to texture unit zero after linking.

use glow::HasContext;
use naga::back::glsl;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{ShaderStage, proc};

use crate::loader::native::shader;

pub(super) const NEAREST: &str = "fn effect(uv: vec2f) -> vec4f { return nearest(uv); }";

fn sources(effect: &str, intermediate: bool) -> Result<[String; 2], String> {
    let text = shader(effect);
    let module = naga::front::wgsl::parse_str(&text).map_err(|e| e.emit_to_string(&text))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| e.emit_to_string(&text))?;
    if module
        .global_variables
        .iter()
        .any(|(_, var)| var.binding.is_some_and(|b| b.group != 0 || b.binding != 0))
    {
        return Err("GL effects support only the frame texture at group 0 binding 0".into());
    }
    // GL texture row zero is at the bottom of an FBO. Flip the vertex Y
    // only when the next pass will read the output as a top-down texture.
    let options = glsl::Options {
        version: glsl::Version::Desktop(330),
        writer_flags: if intermediate {
            glsl::WriterFlags::ADJUST_COORDINATE_SPACE
        } else {
            glsl::WriterFlags::empty()
        },
        ..Default::default()
    };
    let translate = |shader_stage, entry: &str| -> Result<String, String> {
        let pipeline = glsl::PipelineOptions {
            shader_stage,
            entry_point: entry.into(),
            multiview: None,
        };
        // Naga's image guards require textureQueryLevels (GL 4.3). The
        // shared nearest helper already clamps its level-zero reads.
        let policies = proc::BoundsCheckPolicies {
            index: proc::BoundsCheckPolicy::Restrict,
            ..Default::default()
        };
        let mut source = String::new();
        glsl::Writer::new(&mut source, &module, &info, &options, &pipeline, policies)
            .and_then(|mut writer| writer.write())
            .map_err(|e| format!("GLSL {entry}: {e}"))?;
        Ok(source)
    };
    Ok([
        translate(ShaderStage::Vertex, "vertex")?,
        translate(ShaderStage::Fragment, "fragment")?,
    ])
}

pub(super) fn program(
    gl: &glow::Context,
    effect: &str,
    intermediate: bool,
) -> Result<glow::Program, String> {
    let [vertex, fragment] = sources(effect, intermediate)?;
    // SAFETY: The compositor's desktop GL context is current. Mark each
    // shader for deletion after attachment, including on link failure.
    unsafe {
        let program = gl.create_program()?;
        let link = || -> Result<(), String> {
            for (stage, source) in [
                (glow::VERTEX_SHADER, vertex),
                (glow::FRAGMENT_SHADER, fragment),
            ] {
                let shader = gl.create_shader(stage)?;
                gl.shader_source(shader, &source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    return Err(format!("GL shader compile: {log}"));
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(format!(
                    "GL shader link: {}",
                    gl.get_program_info_log(program)
                ));
            }
            Ok(())
        };
        if let Err(error) = link() {
            gl.delete_program(program);
            return Err(error);
        }
        Ok(program)
    }
}
