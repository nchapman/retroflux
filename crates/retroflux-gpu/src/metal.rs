//! One producer-owned Metal mailbox. A queue copy decouples its lifetime from
//! retained frames, display redraws and captures; only the copy gates reuse.
use std::ffi::c_void;
use std::sync::Arc;

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLPixelFormat, MTLResource, MTLTexture, MTLTextureType};
use wgpu::hal::api::Metal;

use super::{Frame, Output};

pub struct MetalSource {
    output: Output,
    source: wgpu::Texture,
    pool: Vec<Arc<wgpu::Texture>>,
    last: Option<wgpu::SubmissionIndex>,
}

impl Output {
    /// Borrowed for the lifetime of the output device.
    pub fn metal_device(&self) -> Option<*mut c_void> {
        // SAFETY: Only borrow the native device, without changing its state.
        let hal = unsafe { self.device.as_hal::<Metal>() }?;
        Some(Retained::as_ptr(hal.raw_device()).cast_mut().cast())
    }

    /// Check compatibility before consuming the producer's frame.
    ///
    /// # Safety
    /// `texture` must be a borrowed, live id<MTLTexture> or null.
    pub unsafe fn check_metal_texture(
        &self,
        texture: *mut c_void,
        width: u32,
        height: u32,
        bgra: bool,
    ) -> Result<(), &'static str> {
        // SAFETY: Caller lends the texture for this call.
        let raw = unsafe { texture.cast::<ProtocolObject<dyn MTLTexture>>().as_ref() }
            .ok_or("missing Metal texture")?;
        let format = if bgra {
            MTLPixelFormat::BGRA8Unorm
        } else {
            MTLPixelFormat::RGBA8Unorm
        };
        if Some(Retained::as_ptr(&raw.device()).cast_mut().cast()) != self.metal_device()
            || raw.pixelFormat() != format
            || raw.textureType() != MTLTextureType::Type2D
            || raw.width() != width as usize
            || raw.height() != height as usize
            || raw.mipmapLevelCount() != 1
            || raw.sampleCount() != 1
            || raw.arrayLength() != 1
            || width.max(height) > self.device.limits().max_texture_dimension_2d
        {
            return Err("incompatible Metal mailbox device, size or format");
        }
        Ok(())
    }

    /// Import the producer's initialized mailbox as a copy source.
    ///
    /// # Safety
    /// `texture` must be a live, fully initialized, blit-readable id<MTLTexture>.
    /// Keep its storage alive until drop. Wait before rewriting it and complete
    /// all external writes before each receive.
    pub unsafe fn metal_source(
        &self,
        texture: *mut c_void,
        width: u32,
        height: u32,
        bgra: bool,
    ) -> Result<MetalSource, String> {
        // SAFETY: The caller lends a live Metal texture.
        unsafe { self.check_metal_texture(texture, width, height, bgra)? };
        let format = if bgra {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: The descriptor matches the checked native object on this exact
        // device. Retain it for HAL and preserve the producer's initial contents.
        let source = unsafe {
            let raw = Retained::retain(texture.cast()).ok_or("retaining Metal mailbox")?;
            let hal = wgpu::hal::metal::Device::texture_from_raw(
                raw,
                format,
                MTLTextureType::Type2D,
                1,
                1,
                size.into(),
                None,
            );
            self.device.create_texture_from_hal::<Metal>(
                hal,
                &wgpu::TextureDescriptor {
                    label: Some("Metal mailbox"),
                    size,
                    format,
                    dimension: wgpu::TextureDimension::D2,
                    mip_level_count: 1,
                    sample_count: 1,
                    usage: wgpu::TextureUsages::COPY_SRC,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                },
                wgpu::TextureUses::COPY_SRC,
                true,
            )
        };
        Ok(MetalSource {
            output: self.clone(),
            source,
            pool: Vec::new(),
            last: None,
        })
    }
}

// Latest, queued, consumer and renderer may each pin a distinct image.
const MAX_FRAMES: usize = 5;

impl MetalSource {
    /// Check capacity before consuming one-shot Vulkan work. A held lease can
    /// be released concurrently, but only this producer can issue a new one.
    pub fn prepare(&mut self) -> Result<(), &'static str> {
        if self.pool.len() >= MAX_FRAMES && self.pool.iter().all(|t| Arc::strong_count(t) > 1) {
            return Err("all hardware frame slots held");
        }
        self.wait().map_err(|_| "waiting for Metal mailbox")
    }

    fn wait(&mut self) -> Result<(), String> {
        if let Some(index) = &self.last {
            self.output
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(index.clone()),
                    // A timeout cannot authorize overwriting or freeing the
                    // external backing store while the blit may still read it.
                    timeout: None,
                })
                .map_err(|e| format!("retiring Metal mailbox: {e}"))?;
            self.last = None;
        }
        Ok(())
    }

    pub fn receive(&mut self) -> Result<Frame, String> {
        let output = &self.output;
        let texture = if let Some(texture) = self.pool.iter().find(|t| Arc::strong_count(t) == 1) {
            texture.clone()
        } else {
            if self.pool.len() >= MAX_FRAMES {
                return Err("all hardware frame slots held".into());
            }
            // Copy stored bytes; let sampling (not the copy) decode sRGB.
            let format = if output.format.has_srgb_suffix() {
                self.source.format().add_srgb_suffix()
            } else {
                self.source.format()
            };
            let texture = Arc::new(output.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Metal hardware frame"),
                size: self.source.size(),
                format,
                dimension: wgpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                usage: wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            }));
            self.pool.push(texture.clone());
            texture
        };
        let mut encoder = output.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.source.as_image_copy(),
            texture.as_image_copy(),
            texture.size(),
        );
        let index = output
            .queue
            .submit([encoder.finish()])
            .ok_or("Metal frame copy failed")?;
        self.last = Some(index);
        Ok(Frame {
            texture,
            device: output.device.clone(),
            queue: output.queue.clone(),
            capture: Arc::default(),
        })
    }
}

impl Drop for MetalSource {
    fn drop(&mut self) {
        if let Err(error) = self.wait() {
            eprintln!("{error}");
        }
    }
}

#[cfg(test)]
mod tests;
