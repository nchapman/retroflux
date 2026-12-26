//! Preset effects are independent of the core's rendering API.
//! See docs/shaders.md for the GLCore/Vulkan reference and supported semantics.
use super::{Frame, Image, Presenter, Renderer, Result, Viewport, render_pass, shader};
use librashader_presets::{PassMeta, ScaleType, Scaling};
use librashader_reflect::reflect::semantics::{Semantic, TextureSemantics as Texture};
use std::path::Path;

mod glsl;
mod includes;
mod load;
mod mipmap;
mod pass;
use mipmap::Target;
mod uniforms;

type Size = (u32, u32);
type Key = Semantic<Texture>;

impl Presenter {
    /// Replace effects with a trusted local Slang or GLSL preset or single shader.
    /// Relative assets resolve from the preset. Use
    /// `set_shader_passes(&[])` to disable effects. Failure preserves the chain.
    pub fn set_shader_preset(&mut self, path: &Path) -> Result<()> {
        self.renderer.set_shader_preset(path)
    }
}

impl Renderer {
    pub(super) fn set_shader_preset(&mut self, path: &Path) -> Result<()> {
        let result = checked(&self.device, || Chain::load(self, path));
        let chain = result.map_err(|e| format!("loading shader {}: {e}", path.display()))?;
        self.slang = Some(Box::new(chain));
        self.shaders = Default::default();
        Ok(())
    }
}

// Driver validation is asynchronous. Pop every scope even if the compiler
// rejected the preset before creating its final pipeline.
pub(super) fn checked<T>(device: &wgpu::Device, create: impl FnOnce() -> Result<T>) -> Result<T> {
    let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = create();
    let error = pollster::block_on(validation.pop())
        .or(pollster::block_on(internal.pop()))
        .or(pollster::block_on(allocation.pop()));
    if let Some(error) = error {
        return Err(error.into());
    }
    result
}

pub(super) struct Gpu<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub layout: &'a wgpu::BindGroupLayout,
}

struct Pass {
    meta: PassMeta,
    target: wgpu::TextureFormat,
    program: pass::Program,
    mipmap: Option<wgpu::RenderPipeline>,
}

pub(super) struct Chain {
    passes: Vec<Pass>,
    vertices: wgpu::Buffer,
    luts: Vec<Image>,
    legacy: bool,
    target_budget: u64,
    input_mipmap: Option<wgpu::RenderPipeline>,
    feedback: Vec<bool>,
    history: usize,
    state: State,
    transfer: Transfer,
}

#[derive(Default)]
struct State {
    // Index zero is the current input. Never retain external leases as history.
    originals: Vec<Target>,
    outputs: Vec<Target>,
    previous: Vec<Option<Target>>,
    transform: Option<(crate::Rotation, f32)>,
    disabled: bool,
    count: usize,
    viewport: Option<Size>,
    input_size: Option<Size>,
}

fn axis(
    axis: &Scaling,
    source: u32,
    original: u32,
    viewport: u32,
    limit: u32,
    legacy: bool,
) -> Result<u32> {
    let base = match axis.scale_type {
        ScaleType::Input => source,
        ScaleType::Original => original,
        ScaleType::Absolute => 1,
        ScaleType::Viewport => viewport,
    };
    let scaled = base as f32 * axis.factor;
    // GL3 assigns legacy FBO dimensions to unsigned integers (gl3.c:2264).
    let pixels = if legacy {
        scaled.trunc()
    } else {
        scaled.round()
    };
    if !scaled.is_finite() || scaled <= 0. || pixels > limit as f32 {
        return Err(
            format!("invalid Slang target dimension {scaled} (device limit {limit})").into(),
        );
    }
    Ok((pixels as u32).max(1))
}

// Budget the full working set before creating any render targets. Each
// supported format uses at most eight bytes per pixel. All mip levels
// together use less than twice the base level even for a one-row image.
fn reserve(
    remaining: &mut u64,
    size: Size,
    copies: usize,
    mipmaps: bool,
    bytes: u64,
) -> Result<()> {
    let cost = u64::from(size.0) * u64::from(size.1);
    let cost = cost.saturating_mul(bytes * copies as u64 * if mipmaps { 2 } else { 1 });
    *remaining = remaining
        .checked_sub(cost)
        .ok_or("Slang targets exceed 512 MiB budget")?;
    Ok(())
}

#[test]
fn budget_counts_feedback_history_and_mipmaps_together() {
    let mut remaining = 512 << 20;
    reserve(&mut remaining, (4096, 4096), 2, false, 8).unwrap();
    reserve(&mut remaining, (2048, 2048), 8, true, 4).unwrap();
    assert!(reserve(&mut remaining, (1, 1), 1, false, 4).is_err());
}

#[test]
fn invalid_draw_resources_do_not_panic_or_poison_the_next_frame() -> Result<()> {
    use super::tests::{RED, draw, noop_renderer};
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    let preset =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shaders/scanlines.slangp");
    renderer.set_shader_preset(&preset)?;
    renderer.upload((1, 1, &RED))?;
    renderer.slang.as_ref().unwrap().vertices.destroy();
    draw(&mut renderer, (4, 4))?;
    assert!(renderer.slang.as_ref().unwrap().state.disabled);
    renderer.upload((1, 1, &RED))?;
    draw(&mut renderer, (4, 4))?;
    renderer.set_shader_preset(&preset)?;
    draw(&mut renderer, (4, 4))?;
    assert!(!renderer.slang.as_ref().unwrap().state.disabled);
    Ok(())
}

impl Chain {
    pub(super) fn clear(&mut self) {
        self.state = State::default();
        for pass in &mut self.passes {
            pass.program.clear();
        }
    }

    pub(super) fn enabled(&self) -> bool {
        !self.state.disabled
    }

    pub(super) fn disable(&mut self) {
        self.clear();
        self.state.disabled = true;
    }

    fn resize(&mut self, gpu: &Gpu<'_>, original: Size, viewport: Size) -> Result<()> {
        let limit = gpu.device.limits().max_texture_dimension_2d;
        let mut source = original;
        let mut remaining = self.target_budget;
        if self.transfer.encode.is_some() {
            // History is sampled at its own dimensions. Only the recycled
            // destination (slot zero) needs the new input size.
            for slot in 0..=self.history {
                let size = if slot == 0 {
                    original
                } else {
                    self.state
                        .originals
                        .get(slot)
                        .map_or(original, |t| t.image.size())
                };
                reserve(&mut remaining, size, 1, self.input_mipmap.is_some(), 4)?;
            }
        }
        let mut sizes = Vec::with_capacity(self.passes.len());
        for (i, pass) in self.passes.iter().enumerate() {
            let scaling = &pass.meta.scaling;
            // An explicit final FBO is followed by the ordinary viewport blit.
            let size = if scaling.valid {
                (
                    axis(
                        &scaling.x,
                        source.0,
                        original.0,
                        viewport.0,
                        limit,
                        self.legacy,
                    )?,
                    axis(
                        &scaling.y,
                        source.1,
                        original.1,
                        viewport.1,
                        limit,
                        self.legacy,
                    )?,
                )
            } else if i + 1 == self.passes.len() {
                viewport
            } else {
                source
            };
            let bytes = match pass.target {
                wgpu::TextureFormat::Rgba16Float => 8,
                _ => 4,
            };
            reserve(&mut remaining, size, 1, pass.mipmap.is_some(), bytes)?;
            if self.feedback[i] {
                let previous = self
                    .state
                    .previous
                    .get(i)
                    .and_then(Option::as_ref)
                    .map_or(size, |t| t.image.size());
                reserve(&mut remaining, previous, 1, pass.mipmap.is_some(), bytes)?;
            }
            sizes.push(size);
            source = size;
        }
        // Drop stale views and differently sized targets before replacing them.
        for pass in &mut self.passes {
            pass.program.clear();
        }
        let mut originals = std::mem::take(&mut self.state.originals).into_iter();
        let retained_input = originals.next().filter(|t| t.image.size() == original);
        let mut retained: Vec<_> = self
            .state
            .outputs
            .drain(..)
            .zip(&sizes)
            .map(|(target, &size)| (target.image.size() == size).then_some(target))
            .collect();
        let mut outputs = Vec::new();
        let mut previous = Vec::new();
        for (i, (pass, size)) in self.passes.iter().zip(sizes).enumerate() {
            let allocate = || Target::new(gpu, size, pass.target, pass.mipmap.is_some());
            outputs.push(
                retained
                    .get_mut(i)
                    .and_then(Option::take)
                    .unwrap_or_else(allocate),
            );
            previous.push(self.feedback[i].then(|| {
                self.state
                    .previous
                    .get_mut(i)
                    .and_then(Option::take)
                    .unwrap_or_else(allocate)
            }));
        }
        if self.transfer.encode.is_some() {
            let allocate = || {
                Target::new(
                    gpu,
                    original,
                    wgpu::TextureFormat::Rgba8Unorm,
                    self.input_mipmap.is_some(),
                )
            };
            self.state
                .originals
                .push(retained_input.unwrap_or_else(allocate));
            self.state.originals.extend(originals);
            self.state.originals.resize_with(self.history + 1, allocate);
        }
        self.state.outputs = outputs;
        self.state.previous = previous;
        Ok(())
    }

    pub(super) fn apply<'a>(
        &'a mut self,
        gpu: Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        frame: &'a Frame,
        viewport: Size,
        rotation: crate::Rotation,
        aspect: f32,
    ) -> Result<(&'a Image, Option<&'a wgpu::RenderPipeline>)> {
        if self.state.disabled {
            return Ok((&frame.image, None));
        }
        let original = frame.image.size();
        let redraw = self.state.viewport != Some(viewport)
            || frame.fresh
            || self.state.transform != Some((rotation, aspect));
        if !redraw {
            return Ok(self.output());
        }
        let advance = self.state.viewport.is_some() && frame.fresh;
        // As in shader_vulkan.cpp:901–949, keep the previous read targets
        // intact and resize only the recycled write side after the swap.
        let state = &mut self.state;
        if advance {
            state.count = state.count.wrapping_add(1);
            if !state.originals.is_empty() {
                state.originals.rotate_right(1);
            }
            for (current, old) in state.outputs.iter_mut().zip(&mut state.previous) {
                if let Some(old) = old {
                    std::mem::swap(current, old);
                }
            }
        }
        let resize = state.viewport != Some(viewport)
            || state.input_size != Some(original)
            || state
                .originals
                .first()
                .is_some_and(|t| t.image.size() != original)
            || state
                .outputs
                .iter()
                .zip(&state.previous)
                .any(|(out, prev)| {
                    prev.as_ref()
                        .is_some_and(|t| t.image.size() != out.image.size())
                });
        if resize {
            self.resize(&gpu, original, viewport)?;
        }
        let state = &mut self.state;
        state.viewport = Some(viewport);
        state.transform = Some((rotation, aspect));
        state.input_size = Some(original);
        let input = if let Some(target) = state.originals.first() {
            let mut pass = render_pass(encoder, &target.base().view);
            frame.image.draw(
                &mut pass,
                self.transfer.encode.as_ref().expect("input copy pipeline"),
                Viewport {
                    x: 0,
                    y: 0,
                    width: original.0,
                    height: original.1,
                },
                Default::default(),
            );
            drop(pass);
            if let Some(pipeline) = &self.input_mipmap {
                target.generate(encoder, pipeline);
            }
            &target.image
        } else {
            &frame.image
        };
        let count = self.passes.len();
        for (i, pass) in self.passes.iter_mut().enumerate() {
            let target = &state.outputs[i];
            let resolve = |key: Key| {
                let n = key.index;
                match key.semantics {
                    Texture::Source if i > 0 => &state.outputs[i - 1].image,
                    Texture::Source | Texture::Original => input,
                    Texture::OriginalHistory if n == 0 => input,
                    Texture::OriginalHistory => &state.originals[n].image,
                    Texture::PassOutput => &state.outputs[n].image,
                    Texture::PassFeedback => &state.previous[n].as_ref().unwrap().image,
                    Texture::User => &self.luts[n],
                }
            };
            pass.program.draw(
                &gpu,
                encoder,
                &self.vertices,
                target.base(),
                uniforms::Frame {
                    final_pass: self.legacy || (i + 1 == count && !pass.meta.scaling.valid),
                    output: target.image.size(),
                    viewport: rotation.size(viewport),
                    count: pass.meta.get_frame_count(state.count),
                    rotation,
                    aspect,
                },
                resolve,
            )?;
            if let Some(pipeline) = &pass.mipmap {
                target.generate(encoder, pipeline);
            }
        }
        Ok(self.output())
    }

    fn output(&self) -> (&Image, Option<&wgpu::RenderPipeline>) {
        (
            &self.state.outputs.last().unwrap().image,
            self.transfer.decode.as_ref(),
        )
    }
}

// RetroArch samples the core's encoded bytes as UNORM. Only explicit sRGB
// FBOs perform transfer conversion. Compensate for our sRGB surface views at
// both ends, not between passes. Linear surfaces need no conversion.
struct Transfer {
    encode: Option<wgpu::RenderPipeline>,
    decode: Option<wgpu::RenderPipeline>,
}

impl Transfer {
    fn new(renderer: &Renderer, copy_input: bool) -> Result<Self> {
        let srgb = renderer.output_format.has_srgb_suffix();
        let pipeline = |format, source| {
            shader::pipeline(&renderer.device, &renderer.pipeline_layout, format, source)
        };
        let encode = if srgb {
            Some(pipeline(
                wgpu::TextureFormat::Rgba8Unorm,
                r#"
fn effect(uv: vec2f) -> vec4f {
    let c = nearest(uv);
    return vec4f(select(1.055 * pow(c.rgb, vec3f(1./2.4)) - 0.055, 12.92 * c.rgb, c.rgb <= vec3f(0.0031308)), c.a);
}"#,
            )?)
        } else if copy_input {
            Some(pipeline(wgpu::TextureFormat::Rgba8Unorm, shader::NEAREST)?)
        } else {
            None
        };
        let decode = if srgb {
            Some(pipeline(
                renderer.output_format,
                r#"
fn effect(uv: vec2f) -> vec4f {
    let c = nearest(uv);
    return vec4f(select(pow((c.rgb + 0.055) / 1.055, vec3f(2.4)), c.rgb / 12.92, c.rgb <= vec3f(0.04045)), c.a);
}"#,
            )?)
        } else {
            None
        };
        Ok(Self { encode, decode })
    }
}
