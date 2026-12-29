//! Like RetroArch 69a4f0e, gfx/drivers/vulkan.c:4839–5237, build offscreen
//! passes first, then draw the viewport and UI in the same final pass. Only
//! normalization ever samples the core view, including when WSI times out.
use std::rc::Rc;
use std::sync::{Arc, Weak};

use ash::vk;

use super::pipeline::{Pipeline, encode_mask};
use super::texture::{Texture, Upload};
use super::{Context, Frame, Fresh, RGBA, Readback, Shared, Source};
use crate::loader::native::{Capture, NativeComposition, NativeOverlay, effect};

use retroflux_video::frame_shader::{NEAREST, fractional};

#[derive(Clone, Default)]
pub(super) struct Scene {
    retained: Option<Rc<Texture>>,
    effects: Option<Rc<Effects>>,
    intermediate: [Option<Rc<Texture>>; 2],
    // In-flight scenes need only the GPU image, not old CPU pixel buffers.
    overlay: Option<(Weak<NativeOverlay>, Rc<Texture>)>,
    dirty: bool,
}

struct Effects {
    texts: Arc<[String]>,
    format: vk::Format,
    offscreen: Vec<Pipeline>,
    output: Pipeline,
    coverage: Option<Pipeline>,
}

pub(super) struct Output<'a> {
    pub rotation: retroflux_video::Rotation,
    pub overlay: &'a Pipeline,
    pub format: vk::Format,
    pub layout: vk::ImageLayout,
    pub framebuffer: vk::Framebuffer,
    pub extent: vk::Extent2D,
    pub viewport: vk::Rect2D,
}

impl Effects {
    fn new(
        ctx: &Context,
        output: &Output<'_>,
        texts: &Arc<[String]>,
    ) -> Result<Self, effect::Error> {
        let (last, passes) = texts
            .split_last()
            .map_or((NEAREST, &[][..]), |(text, rest)| (text.as_str(), rest));
        let offscreen = passes
            .iter()
            .enumerate()
            .map(|(i, text)| {
                Pipeline::effect(
                    &ctx.device,
                    RGBA,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    text,
                )
                .map_err(|error| error.pass(i))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            texts: texts.clone(),
            format: output.format,
            offscreen,
            // Keep both stock draws with the scene. Resizing a paused frame
            // across an integer boundary only changes the pipeline selection.
            coverage: if texts.is_empty() {
                effect::optional_coverage(Pipeline::coverage(
                    &ctx.device,
                    output.format,
                    output.layout,
                ))?
            } else {
                None
            },
            output: Pipeline::effect(&ctx.device, output.format, output.layout, last)
                .map_err(|error| error.pass(passes.len()))?,
        })
    }
}

fn clipped(overlay: &NativeOverlay, extent: vk::Extent2D) -> Option<vk::Rect2D> {
    let (x, y, w, h) = overlay.rect;
    let width = w.min(extent.width.saturating_sub(x));
    let height = h.min(extent.height.saturating_sub(y));
    (width != 0 && height != 0).then_some(vk::Rect2D {
        offset: vk::Offset2D {
            x: x as i32,
            y: y as i32,
        },
        extent: vk::Extent2D { width, height },
    })
}

fn target(
    slot: &mut Option<Rc<Texture>>,
    ctx: &Context,
    extent: vk::Extent2D,
    pass: vk::RenderPass,
) -> Result<bool, &'static str> {
    if slot.as_ref().is_some_and(|t| t.extent == extent) {
        return Ok(false);
    }
    *slot = Some(Rc::new(Texture::new(ctx, extent, Some(pass))?));
    Ok(true)
}

impl Scene {
    pub fn invalidate_frame(&mut self) {
        self.retained = None;
    }

    pub fn frame_size(&self) -> Option<(u32, u32)> {
        let extent = self.retained.as_ref()?.extent;
        Some((extent.width, extent.height))
    }

    pub fn capture(
        &self,
        ctx: &Context,
        shared: &Shared,
        commands: &mut Readback,
    ) -> Result<Option<Capture>, &'static str> {
        let Some(texture) = &self.retained else {
            return Ok(None);
        };
        let vk::Extent2D { width, height } = texture.extent;
        let mut frame = Frame::default();
        frame.source = Some(texture.source);
        let mut bytes = Vec::new();
        // This private transfer submits on the same queue, restores the
        // sampled layout and never consumes core work or its sync index.
        commands.read(ctx, shared, frame, width, height, &mut bytes)?;
        for pixel in bytes.as_chunks_mut::<4>().0 {
            let [_, r, g, b] = u32::from_ne_bytes(*pixel).to_be_bytes();
            *pixel = [r, g, b, 255];
        }
        Ok(Some((width, height, bytes)))
    }

    /// # Safety
    /// `cmd` records outside a pass in this idle slot. The core guarantees
    /// a sampled view covering `extent` and synchronizes fragment reads via
    /// its command buffers or semaphore waits. Retain this scene until idle.
    pub unsafe fn normalize(
        &mut self,
        ctx: &Context,
        cmd: vk::CommandBuffer,
        slot: usize,
        pipeline: &Pipeline,
        source: Source,
        fresh: Fresh,
    ) -> Result<(), &'static str> {
        let Fresh { extent, flip } = fresh;
        target(&mut self.retained, ctx, extent, pipeline.render_pass())?;
        let texture = self.retained.as_ref().unwrap();
        let constants = [
            extent.width,
            extent.height,
            u32::from(flip),
            encode_mask(source.format, source.components),
        ];
        // SAFETY: Matching framebuffer and exact active size. No layout
        // change or transfer usage required on the core's image.
        unsafe {
            pipeline.begin(cmd, texture.framebuffer, extent);
            pipeline.draw(
                cmd,
                slot,
                extent.into(),
                &source,
                constants,
                Default::default(),
            );
            ctx.device.cmd_end_render_pass(cmd);
        }
        self.dirty = true;
        Ok(())
    }

    /// # Safety
    /// `cmd` records outside a pass in this idle slot. The output is acquired
    /// and compatible with its overlay pass. Hold all resources to retirement.
    pub unsafe fn compose(
        &mut self,
        ctx: &Context,
        cmd: vk::CommandBuffer,
        slot: usize,
        upload: &mut Option<Upload>,
        composition: &NativeComposition,
        output: Output<'_>,
    ) -> Result<bool, &'static str> {
        let mut rejected = false;
        let ui = composition
            .overlay
            .as_ref()
            .and_then(|o| clipped(o, output.extent).map(|area| (o, area)));
        if let Some((overlay, _)) = ui {
            if self
                .overlay
                .as_ref()
                .is_none_or(|(old, _)| old.as_ptr() != Arc::as_ptr(overlay))
            {
                let (_, _, width, height) = overlay.rect;
                let extent = vk::Extent2D { width, height };
                let image = match &self.overlay {
                    Some((_, image)) if image.extent == extent => image.clone(),
                    _ => Rc::new(Texture::new(ctx, extent, None)?),
                };
                // SAFETY: This slot's upload buffer has retired. The overlay
                // texture is kept by the scene through the submission.
                unsafe { Upload::record(upload, ctx, cmd, &image, &overlay.rgba)? };
                self.overlay = Some((Arc::downgrade(overlay), image));
            }
        } else {
            self.overlay = None;
            *upload = None;
        }
        let final_draw = if let Some(mut input) = self.retained.as_deref() {
            let texts = &composition.effects;
            if self.effects.as_ref().is_none_or(|e| {
                e.format != output.format || (!Arc::ptr_eq(&e.texts, texts) && e.texts != *texts)
            }) {
                let (effects, fallback) =
                    effect::install(texts, |chain| Effects::new(ctx, &output, chain)).map_err(
                        |error| {
                            retroflux_core::log!("Hardware video: {error}");
                            "creating Vulkan effects"
                        },
                    )?;
                rejected = fallback;
                self.effects = Some(Rc::new(effects));
                self.dirty = true;
            }
            let effects = self.effects.as_ref().unwrap();
            let passes = &effects.offscreen;
            let viewport = output.viewport.extent;
            let (width, height) = output.rotation.size((viewport.width, viewport.height));
            let extent = vk::Extent2D { width, height };
            for (i, image) in self.intermediate.iter_mut().enumerate() {
                if let Some(pipeline) = passes.get(i) {
                    self.dirty |= target(image, ctx, extent, pipeline.render_pass())?;
                } else {
                    *image = None;
                }
            }
            for (i, pipeline) in passes.iter().enumerate() {
                let image = self.intermediate[i % 2].as_deref().unwrap();
                if self.dirty {
                    // SAFETY: Alternate compatible, distinct targets. The pass
                    // dependencies order sampling and reuse across submissions.
                    unsafe {
                        pipeline.begin(cmd, image.framebuffer, extent);
                        pipeline.draw(
                            cmd,
                            slot,
                            extent.into(),
                            &input.source,
                            [0; 4],
                            Default::default(),
                        );
                        ctx.device.cmd_end_render_pass(cmd);
                    }
                }
                input = image;
            }
            self.dirty = false;
            let pipeline = effects
                .coverage
                .as_ref()
                .filter(|_| fractional((input.extent.width, input.extent.height), (width, height)))
                .unwrap_or(&effects.output);
            Some((pipeline, &input.source))
        } else {
            None
        };
        // SAFETY: The final effect and overlay use compatible render passes,
        // distinct descriptor sets and clipped output rectangles. Clear even
        // before the first frame so a paused menu has a black background.
        unsafe {
            output.overlay.begin(cmd, output.framebuffer, output.extent);
            if let Some((pipeline, source)) = final_draw {
                pipeline.draw(cmd, slot, output.viewport, source, [0; 4], output.rotation);
            }
            if let Some((overlay, area)) = ui {
                let (_, image) = self.overlay.as_ref().unwrap();
                output.overlay.draw(
                    cmd,
                    slot,
                    area,
                    &image.source,
                    [overlay.rect.0, overlay.rect.1, 0, 0],
                    Default::default(),
                );
            }
            ctx.device.cmd_end_render_pass(cmd);
        }
        Ok(rejected)
    }
}

#[cfg(test)]
mod pixels;
