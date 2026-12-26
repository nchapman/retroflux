//! RetroArch 69a4f0e gfx/drivers_shader/shader_glsl.c:492–512, 750–805,
//! 1143–1156. Resolve each stage's macros before interpreting declarations:
//! even the storage qualifiers are commonly hidden behind COMPAT_* macros.
use super::Result;
use librashader_common::ImageFormat;
use librashader_pack::PassResource;
use librashader_preprocess::{ShaderParameter, ShaderSource};
use librashader_presets::ShaderPreset;
use pp_rs::{pp::Preprocessor, token::TokenValue};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub(super) fn translate(preset: &mut ShaderPreset) -> Result<Vec<PassResource>> {
    let mut aliases = BTreeMap::new();
    for (i, pass) in preset.passes.iter().enumerate() {
        if let Some(alias) = &pass.meta.alias {
            aliases.insert(alias.to_string(), i);
        }
    }
    // Parameters belong to the preset: a later pass may declare a uniform
    // whose pragma only appears in the first pass (e.g. super-xBR).
    let mut template = ShaderSource {
        vertex: String::new(),
        fragment: String::new(),
        name: None,
        parameters: Default::default(),
        format: ImageFormat::Unknown,
    };
    let mut sources = Vec::new();
    let mut remaining = 16 * 1024 * 1024;
    for pass in &preset.passes {
        let mut bytes = Vec::new();
        std::fs::File::open(&pass.path)?
            .take(remaining + 1)
            .read_to_end(&mut bytes)?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or("GLSL sources exceed 16 MiB")?;
        // RetroArch 69a4f0e shader_glsl.c:573–586 reads bytes. Legacy
        // comments need not be UTF-8, but pp-rs requires a string.
        let text = String::from_utf8_lossy(&bytes);
        sources.push(parameters(&text, &mut template)?);
    }
    let mut passes = Vec::new();
    for (index, pass) in std::mem::take(&mut preset.passes).into_iter().enumerate() {
        let window = index + 1 == preset.pass_count as usize && !pass.meta.scaling.valid;
        let env = Environment {
            index,
            window,
            aliases: &aliases,
            preset,
        };
        let data = env
            .compile(&sources[index], template.clone())
            .map_err(|e| format!("GLSL pass {} ({}): {e}", index + 1, pass.path.display()))?;
        passes.push(PassResource {
            data,
            meta: pass.meta,
        });
    }
    Ok(passes)
}

struct Environment<'a> {
    window: bool,
    index: usize,
    aliases: &'a BTreeMap<String, usize>,
    preset: &'a ShaderPreset,
}

// The desktop preprocessor doesn't need quoted parameter descriptions, which
// aren't valid GLSL tokens. Parse them before processing #ifdef branches.
fn parameters(text: &str, shader: &mut ShaderSource) -> Result<String> {
    let mut code = String::new();
    for line in text.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("#pragma parameter ") {
            let (name, rest) = rest
                .split_once('"')
                .ok_or("missing parameter description")?;
            let (description, values) = rest
                .split_once('"')
                .ok_or("unterminated parameter description")?;
            let mut values = values.split_whitespace();
            let initial = values.next().ok_or("missing default")?.parse()?;
            let minimum: f32 = values.next().ok_or("missing minimum")?.parse()?;
            let maximum: f32 = values.next().ok_or("missing maximum")?.parse()?;
            let step = values
                .next()
                .filter(|v| !v.starts_with("//"))
                .map(str::parse)
                .transpose()?
                .unwrap_or((maximum - minimum) * 0.1);
            let param = ShaderParameter {
                id: name.trim().into(),
                description: description.into(),
                initial,
                minimum,
                maximum,
                step,
            };
            shader.parameters.insert(param.id.clone(), param);
        } else {
            code.push_str(line);
        }
        code.push('\n');
    }
    Ok(code)
}

#[derive(Default)]
struct Interface {
    fields: BTreeMap<String, String>,
    samplers: BTreeSet<String>,
    varyings: BTreeMap<String, usize>,
    next_location: usize,
}

impl Interface {
    fn header(&self, vertex: bool) -> String {
        let mut out =
            String::from("#version 450\nlayout(std140,set=0,binding=0) uniform Retroflux {\n");
        for (name, ty) in &self.fields {
            out.push_str(&format!("{ty} {name};\n"));
        }
        out.push_str("};\n");
        if vertex {
            return out;
        }
        for (i, name) in self.samplers.iter().enumerate() {
            out.push_str(&format!(
                "layout(set=0,binding={}) uniform sampler2D {name};\n",
                i + 1
            ));
        }
        out
    }
}

impl Environment<'_> {
    fn compile(&self, code: &str, mut shader: ShaderSource) -> Result<ShaderSource> {
        let mut interface = Interface::default();
        interface.fields.insert("MVP".into(), "mat4".into());
        let vertex = self.stage(code, true, &shader, &mut interface)?;
        let fragment = self.stage(code, false, &shader, &mut interface)?;
        let header = interface.header(true);
        shader.vertex = format!(
            "{header}layout(location=0) in vec4 rfPosition;\nlayout(location=1) in vec2 rfUV;\n{vertex}"
        );
        shader.fragment = format!("{}{fragment}", interface.header(false));
        Ok(shader)
    }

    fn tokens(&self, text: &str, vertex: bool) -> Result<Vec<String>> {
        let mut pp = Preprocessor::new(text);
        let version = text
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("#version ")?
                    .split_whitespace()
                    .next()
            })
            .unwrap_or("330");
        let mut define = |name: &str, value: &str| {
            pp.add_define(name, value)
                .map_err(|e| format!("GLSL define {name}: {e:?}"))
        };
        define("__VERSION__", version)?;
        define(if vertex { "VERTEX" } else { "FRAGMENT" }, "1")?;
        for flag in [
            "PARAMETER_UNIFORM",
            "_HAS_ORIGINALASPECT_UNIFORMS",
            "_HAS_FRAMETIME_UNIFORMS",
        ] {
            define(flag, "1")?;
        }
        for name in self.aliases.keys() {
            define(&format!("{name}_ALIAS"), "1")?;
        }
        let mut tokens = Vec::new();
        for token in pp {
            let token = token.map_err(|e| format!("preprocessing GLSL: {e:?}"))?;
            let loc = token.location;
            let value = match token.value {
                TokenValue::Ident(word) => word,
                TokenValue::Punct(_) => text
                    .get(loc.start as usize..loc.end as usize)
                    .ok_or("invalid punctuation span")?
                    .to_owned(),
                // glslang folds even float division in double precision
                // (MachineIndependent/Constant.cpp, EOpDiv). Print the exact
                // f32 operand at that precision, not its shorter f32 spelling.
                TokenValue::Float(f) => format!("{:?}", f64::from(f.value)),
                TokenValue::Integer(i) if i.signed => i.value.to_string(),
                TokenValue::Integer(i) => format!("{}u", i.value),
                TokenValue::Version(_) | TokenValue::Pragma(_) => continue,
                TokenValue::Extension(_) => return Err("GLSL extensions are not supported".into()),
            };
            tokens.push(value);
        }
        Ok(tokens)
    }

    fn stage(
        &self,
        text: &str,
        vertex: bool,
        shader: &ShaderSource,
        interface: &mut Interface,
    ) -> Result<String> {
        let tokens = self.tokens(text, vertex)?;
        let mut input = tokens.as_slice();
        let mut body = String::new();
        let mut replacements = BTreeMap::new();
        let mut depth = 0i32;
        let mut output = None;
        let mut member = false;
        while let Some((word, rest)) = input.split_first() {
            input = rest;
            if depth == 0
                && matches!(
                    word.as_str(),
                    "attribute" | "in" | "out" | "varying" | "uniform" | "precision"
                )
            {
                let end = input
                    .iter()
                    .position(|t| t == ";")
                    .ok_or("unterminated GLSL declaration")?;
                let mut decl = &input[..end];
                input = &input[end + 1..];
                if word == "precision" {
                    continue;
                }
                if matches!(
                    decl.first().map(String::as_str),
                    Some("highp" | "mediump" | "lowp")
                ) {
                    decl = &decl[1..];
                }
                let [ty, name, tail @ ..] = decl else {
                    return Err("invalid GLSL declaration".into());
                };
                if !tail.is_empty() && !(tail.len() == 3 && tail[0] == "[" && tail[2] == "]") {
                    return Err(format!("unsupported GLSL declaration: {}", decl.join(" ")).into());
                }
                if word == "uniform" {
                    if !input.contains(name) {
                        continue;
                    }
                    if !tail.is_empty() {
                        return Err("GLSL uniform arrays are unsupported".into());
                    }
                    replacements.insert(name.as_str(), self.uniform(ty, name, shader, interface)?);
                } else if word == "attribute" || (vertex && word == "in") {
                    let key = name.strip_prefix("ruby").unwrap_or(name);
                    let expr = match key {
                        "VertexCoord" => "rfPosition",
                        "COLOR" | "Color" => "vec4(1.0)",
                        _ if key.ends_with("TexCoord") => "vec4(rfUV,0.0,1.0)",
                        _ => return Err(format!("unknown GLSL attribute {name}").into()),
                    };
                    replacements.insert(name.as_str(), format!("{ty}({expr})"));
                } else if !vertex && word == "out" {
                    output = Some(name.as_str());
                    body.push_str(&format!("layout(location=0) out {ty} {name};\n"));
                } else {
                    let location = if vertex {
                        let n = interface.next_location;
                        interface.varyings.insert(name.clone(), n);
                        let slots = if tail.is_empty() { 1 } else { tail[1].parse()? };
                        interface.next_location =
                            n.checked_add(slots).ok_or("too many GLSL varyings")?;
                        n
                    } else {
                        *interface
                            .varyings
                            .get(name)
                            .ok_or_else(|| format!("unmatched GLSL varying {name}"))?
                    };
                    let storage = if vertex { "out" } else { "in" };
                    body.push_str(&format!(
                        "layout(location={location}) {storage} {};\n",
                        decl.join(" ")
                    ));
                }
                continue;
            }
            let value = match word.as_str() {
                "{" | "(" => {
                    depth += 1;
                    word.as_str()
                }
                "}" | ")" => {
                    depth -= 1;
                    word.as_str()
                }
                "texture2D" => "texture",
                "texture2DLod" => "textureLod",
                "gl_FragColor" => *output.get_or_insert("rfColor"),
                // GL FBOs use the source orientation. Only the final window
                // draw has a lower-left origin (gl3.c:3556–3577,3729).
                "gl_FragCoord" if self.window => {
                    interface.fields.insert("OutputSize".into(), "vec4".into());
                    "vec4(gl_FragCoord.x,OutputSize.y-gl_FragCoord.y,gl_FragCoord.zw)"
                }
                "gl_Vertex" => "rfPosition",
                "gl_MultiTexCoord0" => "vec4(rfUV,0.0,1.0)",
                "gl_ModelViewProjectionMatrix" => "MVP",
                _ if member => word,
                _ => replacements
                    .get(word.as_str())
                    .map_or(word.as_str(), String::as_str),
            };
            member = word == ".";
            body.push_str(value);
            body.push(if word == ";" { '\n' } else { ' ' });
        }
        if output == Some("rfColor") {
            body.insert_str(0, "layout(location=0) out vec4 rfColor;\n");
        }
        Ok(body)
    }

    fn texture(&self, prefix: &str) -> Result<String> {
        let pass = match prefix {
            "" => return Ok("Source".into()),
            "Orig" => return Ok("Original".into()),
            "Feedback" if self.preset.feedback_pass >= 0 => {
                return Ok(format!("PassFeedback{}", self.preset.feedback_pass));
            }
            "Prev" => return Ok("OriginalHistory1".into()),
            _ if self.aliases.contains_key(prefix) => Some(self.aliases[prefix]),
            _ if let Some(n) = prefix.strip_prefix("Prev") => {
                return Ok(format!(
                    "OriginalHistory{}",
                    n.parse::<usize>()?
                        .checked_add(1)
                        .ok_or("invalid history")?
                ));
            }
            _ if let Some(n) = prefix.strip_prefix("PassPrev") => {
                let n: usize = n.parse()?;
                if n == self.index + 1 {
                    return Ok("Original".into());
                }
                self.index.checked_sub(n)
            }
            _ => prefix
                .strip_prefix("Pass")
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1)),
        };
        let pass = pass
            .filter(|&n| n < self.index)
            .ok_or_else(|| format!("unknown GLSL texture prefix {prefix}"))?;
        Ok(format!("PassOutput{pass}"))
    }

    fn uniform(
        &self,
        ty: &str,
        name: &str,
        shader: &ShaderSource,
        interface: &mut Interface,
    ) -> Result<String> {
        let key = name.strip_prefix("ruby").unwrap_or(name);
        if ty == "sampler2D" {
            let sampler = if self
                .preset
                .textures
                .iter()
                .any(|lut| lut.meta.name.as_str() == name)
            {
                name.to_string()
            } else {
                self.texture(
                    key.strip_suffix("Texture")
                        .ok_or_else(|| format!("unknown sampler {name}"))?,
                )?
            };
            interface.samplers.insert(sampler.clone());
            return Ok(sampler);
        }
        let (field, kind) = match key {
            "MVPMatrix" => ("MVP".to_owned(), "mat4"),
            "OutputSize" | "FinalViewportSize" => (key.into(), "vec4"),
            "FrameCount" | "Rotation" | "FrameTimeDelta" => (key.into(), "uint"),
            "FrameDirection" => (key.into(), "int"),
            "OriginalAspect" | "OriginalAspectRotated" | "OriginalFPS" => (key.into(), "float"),
            "OriginalAspectRotAted" => ("OriginalAspectRotated".into(), "float"),
            _ if shader.parameters.keys().any(|id| id.as_str() == name) => (name.into(), "float"),
            _ => {
                let prefix = key
                    .strip_suffix("InputSize")
                    .or_else(|| key.strip_suffix("TextureSize"))
                    .ok_or_else(|| format!("unknown GLSL uniform {name}"))?;
                let tex = self.texture(prefix)?;
                let split = tex.find(|c: char| c.is_ascii_digit()).unwrap_or(tex.len());
                (format!("{}Size{}", &tex[..split], &tex[split..]), "vec4")
            }
        };
        interface.fields.insert(field.clone(), kind.into());
        Ok(if kind == "vec4" && ty == "vec2" {
            format!("{field}.xy")
        } else if kind != ty {
            format!("{ty}({field})")
        } else {
            field
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librashader_presets::ShaderFeatures;
    use std::fs::write;

    #[test]
    fn legacy_comment_bytes_preserve_following_tokens() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let preset = dir.path().join("legacy.glslp");
        write(&preset, "shaders = 1\nshader0 = legacy.glsl\n")?;
        // quilez.glsl and adaptive-sharpen.glsl use single-byte accents and ±.
        write(
            dir.path().join("legacy.glsl"),
            b"/* I\xf1igo Qu\xedlez */
#define SCALE 1.0 // \xb110%
#ifdef VERTEX
void main(){gl_Position=gl_Vertex;}
#else
void main(){gl_FragColor=vec4(SCALE);}
#endif",
        )?;
        let mut preset = ShaderPreset::try_parse(preset, ShaderFeatures::empty())?;
        let passes = translate(&mut preset)?;
        assert!(passes[0].data.vertex.contains("gl_Position = rfPosition ;"));
        assert!(passes[0].data.fragment.contains("rfColor = vec4 ( 1.0 ) ;"));
        Ok(())
    }

    #[test]
    fn oversized_legacy_source_is_rejected_before_decoding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let preset = dir.path().join("large.glslp");
        write(&preset, "shaders = 1\nshader0 = large.glsl\n")?;
        let path = dir.path().join("large.glsl");
        write(&path, b"// \xff")?;
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_len((16 << 20) + 1)?;
        let mut preset = ShaderPreset::try_parse(preset, ShaderFeatures::empty())?;
        let error = translate(&mut preset).unwrap_err().to_string();
        assert!(error.contains("16 MiB"), "{error}");
        Ok(())
    }
}
