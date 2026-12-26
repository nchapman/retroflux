//! GPU frame transport. Only explicit captures map pixels into host memory.
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

#[cfg(target_os = "linux")]
mod bridge;
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
pub use bridge::{Bridge, ChannelOrder, Handles, mailbox_barriers};

#[cfg(target_os = "macos")]
mod metal;
#[cfg(target_os = "macos")]
pub use metal::MetalSource;

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Destination for the hardware producer. Queue and device must be paired.
#[derive(Clone)]
pub struct Output {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Output {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Result<Self, String> {
        if !matches!(
            format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb
        ) {
            return Err("incompatible hardware frame destination".into());
        }
        Ok(Self {
            device,
            queue,
            format,
        })
    }
}

/// A texture lease shared between the producer, display and optional capture.
/// While a frame is published the producer must not write its texture again.
#[derive(Clone)]
pub struct Frame {
    pub texture: Arc<wgpu::Texture>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    capture: Arc<OnceLock<Option<Vec<u8>>>>,
}

impl Frame {
    /// Return unfiltered, top-down RGBA, not the scaled or composited window.
    pub fn pixels(&self) -> Option<&[u8]> {
        self.capture.get_or_init(|| self.readback()).as_deref()
    }

    fn readback(&self) -> Option<Vec<u8>> {
        let row = self.texture.width() * 4;
        let pitch = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Frame capture"),
            size: u64::from(pitch) * u64::from(self.texture.height()),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(pitch),
                    ..Default::default()
                },
            },
            self.texture.size(),
        );
        let index = self.queue.submit([encoder.finish()])?;
        let (tx, rx) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(Duration::from_secs(5)),
            })
            .ok()?;
        rx.try_recv().ok()?.ok()?;
        let data = buffer.slice(..).get_mapped_range().ok()?;
        let mut pixels = Vec::with_capacity((row * self.texture.height()) as usize);
        for line in data.chunks_exact(pitch as usize) {
            pixels.extend_from_slice(&line[..row as usize]);
        }
        // Buffer copies return stored bytes, not the sampled channel order.
        let bgra = matches!(
            self.texture.format(),
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        for pixel in pixels.as_chunks_mut::<4>().0 {
            if bgra {
                pixel.swap(0, 2);
            }
            pixel[3] = 255;
        }
        Some(pixels)
    }
}

/// Enable external semaphore handles where supported, without requiring
/// Vulkan or external memory support for ordinary presentation.
pub fn open_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    // SAFETY: Only add an advertised extension, preserving all the HAL's
    // features, limits and queue choices. Wrap on the exact same adapter.
    unsafe {
        use wgpu::hal::api::Vulkan;
        let extension = ash::khr::external_semaphore_fd::NAME;
        if let Some(raw) = adapter.as_hal::<Vulkan>()
            && raw
                .physical_device_capabilities()
                .supports_extension(extension)
            && let Ok(open) = raw.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(move |args| {
                    if !args.extensions.contains(&extension) {
                        args.extensions.push(extension);
                    }
                })),
            )
        {
            drop(raw);
            return Ok(adapter.create_device_from_hal::<Vulkan>(open, desc)?);
        }
    }
    Ok(pollster::block_on(adapter.request_device(desc))?)
}
