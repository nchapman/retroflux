use super::*;
use librashader_common::{FilterMode, ImageFormat, WrapMode};
use librashader_pack::ShaderPresetPack;
use librashader_presets::{PassConfig, Scale2D, Scaling, ShaderFeatures, ShaderPreset};
use librashader_reflect::{
    back::{CompileShader, targets::WGSL},
    front::SpirvCompilation,
    reflect::{
        ReflectShader,
        naga::{Naga, NagaLoweringOptions},
        presets::CompilePresetTarget,
    },
};
use std::collections::HashMap;
use std::path::Path;
use wgpu::util::DeviceExt;

fn preset(path: &Path, extension: &str) -> Result<ShaderPreset> {
    let path = path.canonicalize()?;
    let features = ShaderFeatures::ORIGINAL_ASPECT_UNIFORMS | ShaderFeatures::FRAMETIME_UNIFORMS;
    match extension {
        "slangp" | "glslp" => Ok(ShaderPreset::try_parse(path, features)?),
        "slang" | "glsl" => {
            let axis = Scaling {
                scale_type: Default::default(),
                factor: Default::default(),
            };
            Ok(ShaderPreset {
                features,
                feedback_pass: -1,
                pass_count: 1,
                passes: vec![PassConfig {
                    path,
                    meta: PassMeta {
                        id: 0,
                        alias: None,
                        filter: FilterMode::Nearest,
                        wrap_mode: WrapMode::ClampToBorder,
                        frame_count_mod: 0,
                        srgb_framebuffer: false,
                        float_framebuffer: false,
                        mipmap_input: false,
                        scaling: Scale2D {
                            valid: false,
                            x: axis.clone(),
                            y: axis,
                        },
                    },
                }],
                textures: vec![],
                parameters: vec![],
            })
        }
        _ => Err("expected a Slang or GLSL preset or shader".into()),
    }
}

fn target_format(format: ImageFormat) -> Result<wgpu::TextureFormat> {
    use wgpu::TextureFormat as F;
    Ok(match format {
        ImageFormat::Unknown | ImageFormat::R8G8B8A8Unorm => F::Rgba8Unorm,
        ImageFormat::R8G8B8A8Srgb => F::Rgba8UnormSrgb,
        ImageFormat::R8Unorm => F::R8Unorm,
        ImageFormat::R8G8Unorm => F::Rg8Unorm,
        ImageFormat::R16Sfloat => F::R16Float,
        ImageFormat::R16G16Sfloat => F::Rg16Float,
        ImageFormat::R16G16B16A16Sfloat => F::Rgba16Float,
        ImageFormat::A2B10G10R10UnormPack32 => F::Rgb10a2Unorm,
        _ => return Err(format!("unsupported Slang framebuffer format: {format:?}").into()),
    })
}

// RetroArch assigns one effective name per pass, then checks uniqueness
// separately for texture and size namespaces (shader_vulkan.cpp:1209).
// The size namespace adds the same "Size" suffix to every texture.
fn normalize_names(pack: &mut ShaderPresetPack) -> Result<()> {
    let mut names = std::collections::HashSet::new();
    let mut register = |name: String| -> Result<()> {
        if !names.insert(name.clone()) {
            return Err(format!("duplicate shader texture name {name}").into());
        }
        Ok(())
    };
    for pass in &mut pack.passes {
        if pass
            .meta
            .alias
            .as_ref()
            .is_some_and(|alias| !alias.is_empty())
        {
            pass.data.name = None;
        }
        if let Some(name) = pass
            .meta
            .alias
            .as_ref()
            .filter(|s| !s.is_empty())
            .or(pass.data.name.as_ref())
        {
            register(name.to_string())?;
            register(format!("{name}Feedback"))?;
        }
    }
    for lut in &pack.textures {
        register(lut.meta.name.to_string())?;
    }
    Ok(())
}

impl Chain {
    pub(super) fn load(renderer: &Renderer, path: &Path) -> Result<Self> {
        let device = &renderer.device;
        let extension = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut preset = preset(path, &extension)?;
        let legacy = matches!(extension.as_str(), "glsl" | "glslp");
        if !(1..=64).contains(&preset.pass_count)
            || preset.passes.len() != preset.pass_count as usize
            || preset
                .passes
                .iter()
                .enumerate()
                .any(|(i, p)| p.meta.id != i as i32)
        {
            return Err("expected 1–64 consecutively numbered shader passes".into());
        }
        // Pack loading decodes all lookup images in parallel. Check headers
        // first, including duplicate references, before committing that memory.
        if preset.textures.len() > 64 {
            return Err("expected at most 64 lookup textures".into());
        }
        let mut target_budget = 512 << 20;
        let mut dimensions = Vec::new();
        for lut in &preset.textures {
            let size = image::image_dimensions(&lut.path)?;
            renderer.check_size(size)?;
            reserve(&mut target_budget, size, 1, lut.meta.mipmap, 4)?;
            dimensions.push(size);
        }
        let mipmaps: Vec<_> = preset.passes.iter().map(|p| p.meta.mipmap_input).collect();
        let samplers: Vec<_> = preset
            .passes
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // GL3's legacy FBOs clamp at the edge (gl3.c:2361); the
                // Slang backends choose mip interpolation separately from
                // spatial filtering (shader_vulkan.cpp:2995–3007).
                let wrap = if legacy {
                    WrapMode::ClampToEdge
                } else {
                    p.meta.wrap_mode
                };
                let interpolate = legacy || mipmaps.get(i + 1) == Some(&true);
                pass::sampler(device, p.meta.filter, wrap, interpolate)
            })
            .collect();
        if !legacy {
            includes::validate(&preset)?;
        }
        let translated = legacy.then(|| glsl::translate(&mut preset)).transpose()?;
        let mut pack =
            ShaderPresetPack::load_from_preset::<Box<dyn std::error::Error + Send + Sync>>(preset)
                .map_err(|e| e.to_string())?;
        if let Some(passes) = translated {
            pack.passes = passes;
        }
        normalize_names(&mut pack)?;
        let mut defaults = HashMap::new();
        for param in pack.passes.iter().flat_map(|p| p.data.parameters.values()) {
            if let Some(old) = defaults.insert(param.id.to_string(), param)
                && old != param
            {
                return Err(format!("conflicting shader parameter {}", param.id).into());
            }
        }
        let mut parameters: HashMap<_, _> = defaults
            .into_iter()
            .map(|(id, p)| (id, p.initial))
            .collect();
        for setting in pack.parameters {
            parameters.insert(setting.name.to_string(), setting.value);
        }
        let (compiled, semantics) =
            WGSL::compile_preset_passes::<SpirvCompilation, Naga, Box<dyn std::error::Error>>(
                pack.passes,
                pack.textures.iter().map(|lut| &lut.meta),
            )?;
        let gpu = Gpu {
            device,
            queue: &renderer.queue,
            layout: &renderer.image_layout,
        };
        let lut_samplers: Vec<_> = pack
            .textures
            .iter()
            .map(|lut| {
                pass::sampler(
                    device,
                    lut.meta.filter_mode,
                    lut.meta.wrap_mode,
                    lut.meta.mipmap,
                )
            })
            .collect();
        let count = compiled.len();
        let mut feedback = vec![false; count];
        let mut history = 0;
        let mut passes = Vec::new();
        for (i, (resource, mut compiler)) in compiled.into_iter().enumerate() {
            let reflection = compiler.reflect(i, &semantics)?;
            let wgsl = compiler.compile(NagaLoweringOptions {
                write_pcb_as_ubo: true,
                sampler_bind_group: 1,
                suppress_derivative_uniformity: true,
            })?;
            for key in reflection
                .meta
                .texture_meta
                .keys()
                .chain(reflection.meta.texture_size_meta.keys())
            {
                let index = key.index;
                match key.semantics {
                    Texture::Original | Texture::Source => (),
                    Texture::PassOutput if index < i => (),
                    Texture::User if index < lut_samplers.len() => (),
                    Texture::OriginalHistory if index <= 64 => history = history.max(index),
                    Texture::PassFeedback if index < count => feedback[index] = true,
                    _ => {
                        return Err(format!(
                            "invalid texture reference {key:?} in shader pass {i}"
                        )
                        .into());
                    }
                }
            }
            let meta = resource.meta;
            let target = if !meta.scaling.valid && i + 1 == count {
                wgpu::TextureFormat::Rgba8Unorm
            } else {
                let format = (legacy || meta.scaling.valid)
                    .then(|| meta.get_format_override())
                    .flatten()
                    .unwrap_or(resource.data.format);
                target_format(format)?
            };
            let uniforms = uniforms::Uniforms::new(device, &reflection, &parameters)?;
            let bindings = reflection
                .meta
                .texture_meta
                .into_iter()
                .map(|(key, t)| {
                    // RetroArch associates filtering with a texture, so aliases
                    // retain the next pass's filter even when sampled much later.
                    let sampler = match key.semantics {
                        Texture::User => &lut_samplers[key.index],
                        Texture::Original | Texture::OriginalHistory => &samplers[0],
                        Texture::PassOutput => &samplers[key.index + 1],
                        Texture::PassFeedback => &samplers[key.index],
                        Texture::Source => &samplers[i],
                    };
                    (key, t.binding, sampler)
                })
                .collect();
            let program = pass::Program::new(
                device,
                uniforms,
                bindings,
                wgsl.vertex,
                wgsl.fragment,
                target,
            )?;
            let mipmap = mipmaps
                .get(i + 1)
                .copied()
                .unwrap_or(false)
                .then(|| mipmap::pipeline(renderer, target))
                .transpose()?;
            passes.push(Pass {
                meta,
                target,
                program,
                mipmap,
            });
        }
        // Naga's SPIR-V reader inverts clip Y. Match top-left texture coordinates
        // to the projected unit square; the normal presentation blit owns rotation.
        let quad: [[f32; 6]; 8] = [
            [-1., -1., 0., 1., 0., 0.],
            [-1., 1., 0., 1., 0., 1.],
            [1., -1., 0., 1., 1., 0.],
            [1., 1., 0., 1., 1., 1.],
            [0., 0., 0., 1., 0., 0.],
            [0., 1., 0., 1., 0., 1.],
            [1., 0., 0., 1., 1., 0.],
            [1., 1., 0., 1., 1., 1.],
        ];
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Slang quad"),
            contents: bytemuck::cast_slice(&quad),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let transfer = Transfer::new(renderer, history > 0 || mipmaps[0])?;
        let input_mipmap = mipmaps[0]
            .then(|| mipmap::pipeline(renderer, wgpu::TextureFormat::Rgba8Unorm))
            .transpose()?;
        let luts = upload_textures(renderer, &gpu, pack.textures, dimensions)?;
        Ok(Self {
            passes,
            legacy,
            target_budget,
            luts,
            input_mipmap,
            feedback,
            history,
            vertices,
            state: Default::default(),
            transfer,
        })
    }
}

// Validate all decoded images before queueing any writes. Even a preset
// replaced before the next draw must submit its staging allocations.
fn upload_textures(
    renderer: &Renderer,
    gpu: &Gpu<'_>,
    textures: Vec<librashader_pack::TextureResource>,
    dimensions: Vec<Size>,
) -> Result<Vec<Image>> {
    if textures.is_empty() {
        return Ok(Vec::new());
    }
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = textures
        .iter()
        .any(|t| t.meta.mipmap)
        .then(|| mipmap::pipeline(renderer, format))
        .transpose()?;
    let mut uploads = Vec::new();
    for (lut, size) in textures.into_iter().zip(dimensions) {
        let rgba: Option<image::RgbaImage> = lut.data.into();
        let rgba = rgba.ok_or("invalid LUT image")?;
        if rgba.dimensions() != size {
            return Err("lookup texture changed while loading".into());
        }
        uploads.push((Target::new(gpu, size, format, lut.meta.mipmap), rgba));
    }
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut images = Vec::new();
    for (target, rgba) in uploads {
        target.image.write(gpu.queue, &rgba);
        if let Some(pipeline) = &pipeline {
            target.generate(&mut encoder, pipeline);
        }
        images.push(target.image);
    }
    gpu.queue
        .submit([encoder.finish()])
        .ok_or("submitting shader lookup textures")?;
    Ok(images)
}
