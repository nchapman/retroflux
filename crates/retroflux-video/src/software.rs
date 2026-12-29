use std::sync::{Arc, OnceLock};

use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};

pub(crate) mod channel;

const MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;

/// Width, height and tightly packed RGBA8 pixels.
pub type Upload<'a> = (u32, u32, &'a [u8]);

/// Tells when the GPU has finished a [`GlesFrame`].
#[cfg(feature = "gles")]
pub trait GlesReady: Send + Sync {
    /// Block until the frame is complete, from any thread. False if the GPU
    /// failed. Later calls return at once.
    fn wait(&self) -> bool;
}

/// A GL_TEXTURE_2D in a shared GLES context. The producing pool
/// retains ownership of the name and won't write it while a lease is held.
/// Wait for `ready` before binding the texture in another context. Finish sampling on the consumer context before releasing the last lease.
#[cfg(feature = "gles")]
#[derive(Clone)]
pub struct GlesFrame {
    pub texture: Arc<std::num::NonZeroU32>,
    pub size: (u32, u32),
    pub bottom_left: bool,
    /// None if the frame is already complete.
    pub ready: Option<Arc<dyn GlesReady>>,
}

#[cfg(feature = "gles")]
impl GlesFrame {
    /// Block until the texture is complete. False if the GPU failed.
    pub fn wait(&self) -> bool {
        self.ready.as_ref().is_none_or(|ready| ready.wait())
    }
}

#[derive(Clone)]
enum External {
    #[cfg(feature = "gpu")]
    Gpu(retroflux_gpu::Frame),
    // Exercise lease delivery without a platform-specific GPU bridge.
    #[cfg(all(test, feature = "gpu"))]
    TestTexture(Arc<wgpu::Texture>),
    #[cfg(feature = "gles")]
    Gles(GlesFrame),
}

#[cfg(any(feature = "gpu", feature = "gles"))]
impl External {
    fn from_resource(resource: &dyn std::any::Any) -> Option<Self> {
        #[cfg(feature = "gpu")]
        if let Some(frame) = resource.downcast_ref::<retroflux_gpu::Frame>() {
            return Some(Self::Gpu(frame.clone()));
        }
        #[cfg(all(test, feature = "gpu"))]
        if let Some(texture) = resource.downcast_ref::<Arc<wgpu::Texture>>() {
            return Some(Self::TestTexture(texture.clone()));
        }
        #[cfg(feature = "gles")]
        if let Some(frame) = resource.downcast_ref::<GlesFrame>() {
            return Some(Self::Gles(frame.clone()));
        }
        None
    }
}

// Channel slots recycle the original allocation. An RGB565 image only needs
// an expanded copy if an RGBA consumer (e.g. a save preview) requests one.
#[derive(Default)]
struct Pixels {
    bytes: Vec<u8>,
    expanded: Option<OnceLock<Option<Vec<u8>>>>,
}

impl Pixels {
    fn rgba(&self) -> Option<&[u8]> {
        let Some(cache) = &self.expanded else {
            return Some(&self.bytes);
        };
        cache
            .get_or_init(|| {
                let mut rgba = Vec::new();
                rgba.try_reserve_exact(self.bytes.len() * 2).ok()?;
                for &bytes in self.bytes.as_chunks::<2>().0 {
                    rgba.extend_from_slice(&expand565(u16::from_ne_bytes(bytes)));
                }
                Some(rgba)
            })
            .as_deref()
    }
}

/// Tightly packed software pixels, one native-endian RGB565 word or RGBA8 array per pixel.
#[derive(Debug, PartialEq, Eq)]
pub enum Image<'a> {
    Rgb565(&'a [[u8; 2]]),
    Rgba(&'a [[u8; 4]]),
}

// Clones share an image until the next submission. Neither a recycled buffer
// nor a presentation counter (which includes repeats) identifies its contents.
#[cfg(feature = "gpu")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameIdentity {
    pub(crate) timeline: u64,
    content: u64,
}

#[cfg(feature = "gpu")]
impl FrameIdentity {
    fn next() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
}

#[cfg(feature = "gpu")]
impl Default for FrameIdentity {
    fn default() -> Self {
        Self {
            timeline: Self::next(),
            content: 0,
        }
    }
}

/// Retains only the latest software frame, copying borrowed pixels on submission.
#[derive(Clone, Default)]
pub struct SoftwareVideo {
    #[cfg(feature = "gpu")]
    pub(crate) identity: FrameIdentity,
    rotation: crate::Rotation,
    external: Option<External>,
    pixels: Arc<Pixels>,
    prefer_rgb565: bool,
    dimensions: Option<(u32, u32)>,
    pending: bool,
    presentations: usize,
    error: Option<&'static str>,
}

impl SoftwareVideo {
    pub fn rotation(&self) -> crate::Rotation {
        self.rotation
    }

    /// Surface callback failures after a step even when no redraw is possible.
    pub fn check(&self) -> Result<(), &'static str> {
        self.error.map_or(Ok(()), Err)
    }

    /// Returns fresh pixels once, in tightly packed RGBA8 order. Conversion errors persist.
    pub fn take_upload(&mut self) -> Result<Option<Upload<'_>>, &'static str> {
        self.take_upload_if_needed(false)
    }

    /// A new or cleared renderer has no cached image, even if a previous
    /// renderer consumed the upload. Packed RGB565 expands on first RGBA access.
    pub fn take_upload_if_needed(
        &mut self,
        renderer_empty: bool,
    ) -> Result<Option<Upload<'_>>, &'static str> {
        let Some((w, h)) = self.upload_dimensions(renderer_empty)? else {
            return Ok(None);
        };
        let rgba = self
            .pixels
            .rgba()
            .ok_or("cannot allocate converted video frame")?;
        self.pending = false;
        Ok(Some((w, h, rgba)))
    }

    fn upload_dimensions(&self, renderer_empty: bool) -> Result<Option<(u32, u32)>, &'static str> {
        self.check()?;
        Ok(self.dimensions.filter(|_| self.pending || renderer_empty))
    }

    /// Like [`Self::take_upload_if_needed`], but borrow the stored format without
    /// expanding frames packed by [`crate::FrameReceiver::prefer_rgb565`].
    pub fn take_image_if_needed(
        &mut self,
        renderer_empty: bool,
    ) -> Result<Option<(u32, u32, Image<'_>)>, &'static str> {
        let Some((w, h)) = self.upload_dimensions(renderer_empty)? else {
            return Ok(None);
        };
        self.pending = false;
        let image = if self.pixels.expanded.is_some() {
            Image::Rgb565(self.pixels.bytes.as_chunks().0)
        } else {
            Image::Rgba(self.pixels.bytes.as_chunks().0)
        };
        Ok(Some((w, h, image)))
    }

    pub(crate) fn image(&mut self) -> Result<(u32, u32, Image<'_>), &'static str> {
        self.take_image_if_needed(true)?
            .ok_or("no software video frame")
    }

    /// Consume a newly published GPU image without scheduling a readback.
    #[cfg(feature = "gpu")]
    pub fn take_texture(&mut self) -> Option<Arc<wgpu::Texture>> {
        match self.external.take() {
            Some(External::Gpu(frame)) => Some(frame.texture),
            #[cfg(test)]
            Some(External::TestTexture(texture)) => Some(texture),
            other => {
                self.external = other;
                None
            }
        }
    }

    /// Keep the lease in the receiver for repeats, pause and overlay redraws.
    #[cfg(feature = "gles")]
    pub fn gles_frame(&self) -> Option<&GlesFrame> {
        match &self.external {
            Some(External::Gles(frame)) => Some(frame),
            _ => None,
        }
    }

    pub fn presentations(&self) -> usize {
        self.presentations
    }

    fn convert(&mut self, frame: VideoFrame<'_>) -> Result<(), &'static str> {
        let (width, height) = (frame.width as usize, frame.height as usize);
        if width == 0 || height == 0 {
            return Err("empty video frame");
        }
        let size = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|&bytes| bytes <= MAX_RGBA_BYTES)
            .ok_or("converted video frame exceeds 256 MiB")?;
        let row = width
            * match frame.format {
                PixelFormat::Xrgb1555 | PixelFormat::Rgb565 => 2,
                PixelFormat::Xrgb8888 => 4,
            };
        // The last row need not have trailing padding.
        let required = frame
            .pitch
            .checked_mul(height - 1)
            .and_then(|offset| offset.checked_add(row))
            .ok_or("video frame pitch overflow")?;
        if frame.pitch < row || frame.data.len() < required {
            return Err("invalid video frame pitch or length");
        }

        // Never copy an old shared image just to overwrite every pixel.
        let pixels = match Arc::get_mut(&mut self.pixels) {
            Some(pixels) => pixels,
            None => {
                self.pixels = Arc::default();
                Arc::get_mut(&mut self.pixels).expect("new pixel buffer is exclusive")
            }
        };
        let native = self.prefer_rgb565 && frame.format == PixelFormat::Rgb565;
        let size = if native { size / 2 } else { size };
        pixels.expanded = native.then(OnceLock::new);
        let output = &mut pixels.bytes;
        output
            .try_reserve_exact(size.saturating_sub(output.len()))
            .map_err(|_| "cannot allocate converted video frame")?;
        output.resize(size, 0);
        for (src, dst) in frame
            .data
            .chunks(frame.pitch)
            .zip(output.chunks_exact_mut(size / height))
        {
            let src = &src[..row];
            if native {
                dst.copy_from_slice(src);
                continue;
            }
            let dst = dst.as_chunks_mut::<4>().0;
            match frame.format {
                PixelFormat::Xrgb8888 => {
                    for (&bytes, pixel) in src.as_chunks::<4>().0.iter().zip(dst) {
                        let [_, r, g, b] = u32::from_ne_bytes(bytes).to_be_bytes();
                        *pixel = [r, g, b, 255];
                    }
                }
                PixelFormat::Xrgb1555 | PixelFormat::Rgb565 => {
                    for (&bytes, pixel) in src.as_chunks::<2>().0.iter().zip(dst) {
                        let value = u16::from_ne_bytes(bytes);
                        *pixel = if frame.format == PixelFormat::Rgb565 {
                            expand565(value)
                        } else {
                            [
                                expand5(value >> 10),
                                expand5(value >> 5),
                                expand5(value),
                                255,
                            ]
                        };
                    }
                }
            }
        }
        self.dimensions = Some((frame.width, frame.height));
        self.pending = true;
        #[cfg(feature = "gpu")]
        {
            self.identity.content = FrameIdentity::next();
        }
        Ok(())
    }
}

fn expand565(value: u16) -> [u8; 4] {
    let green = ((value >> 5) & 63) as u8;
    [
        expand5(value >> 11),
        (green << 2) | (green >> 4),
        expand5(value),
        255,
    ]
}

fn expand5(value: u16) -> u8 {
    let channel = (value & 31) as u8;
    (channel << 3) | (channel >> 2)
}

impl VideoSink for SoftwareVideo {
    fn set_rotation(&mut self, turns: u32) -> bool {
        self.rotation = crate::Rotation::new(turns);
        true
    }

    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        self.external = None;
        self.presentations += 1;
        if self.error.is_none() {
            self.error = self.convert(frame).err();
        }
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        if (self.dimensions.is_none() && self.external.is_none()) || self.error.is_some() {
            return false;
        }
        self.presentations += 1;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// Fit the complete image using the core's intended display aspect.
    Fit,
    /// Fit using the nominal base dimensions, even for high-resolution frames.
    FitBase,
    /// One display pixel per oriented source pixel when it fits.
    Native,
    /// Largest fitting uniform integer multiplier on both axes.
    Integer,
    /// Legacy layout: integer row multiplier with aspect-corrected width.
    WholeRows,
    /// Integer row overscale at the core or base aspect, with guarded clipping.
    Cropped,
    CroppedBase,
    /// Stretch the complete image across the available surface.
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    /// Origin of the full picture, negative where the surface clips it.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    /// Center the full picture on the surface. Clip only after sampling.
    pub fn fit(
        surface: (u32, u32),
        frame: (u32, u32),
        geometry: Geometry,
        scale: Scale,
    ) -> Option<Self> {
        Self::oriented(surface, frame, geometry, scale, false, [u32::MAX; 2])
    }

    pub(crate) fn oriented(
        surface: (u32, u32),
        frame: (u32, u32),
        geometry: Geometry,
        scale: Scale,
        invert: bool,
        limit: [u32; 2],
    ) -> Option<Self> {
        let (sw, sh) = surface;
        if [sw, sh, frame.0, frame.1, geometry.width, geometry.height].contains(&0) {
            return None;
        }
        let base = f64::from(geometry.width) / f64::from(geometry.height);
        let base = if invert { base.recip() } else { base };
        // Base dimensions describe the raster, so they turn with it. A reported
        // aspect is already the shape on screen: RetroArch 69a4f0e
        // gfx/video_driver.c, video_driver_get_core_aspect.
        let core = geometry.aspect_ratio.map_or(base, f64::from);
        if !core.is_finite() || core <= 0.0 {
            return None;
        }
        let aspect = if matches!(scale, Scale::FitBase | Scale::CroppedBase) {
            base
        } else {
            core
        };
        let width_at = |height| (f64::from(height) * aspect).round().max(1.0);
        let center = |width, height| {
            Some(Self {
                x: ((i64::from(sw) - i64::from(width)) / 2) as i32,
                y: ((i64::from(sh) - i64::from(height)) / 2) as i32,
                width,
                height,
            })
        };
        match scale {
            Scale::Fullscreen => return center(sw, sh),
            Scale::Native | Scale::Integer if frame.0 <= sw && frame.1 <= sh => {
                let n = if scale == Scale::Native {
                    1
                } else {
                    (sw / frame.0).min(sh / frame.1)
                };
                return center(n * frame.0, n * frame.1);
            }
            Scale::Cropped | Scale::CroppedBase
                if frame.1 <= sh && width_at(frame.1) <= f64::from(sw) =>
            {
                // RetroArch 69a4f0e gfx/video_driver.c: round the 1x step before
                // overscaling. Unlike RetroArch, turn the base thresholds too:
                // the excess and the allowed loss must be in the same axes.
                let (base_w, base_h) = if invert {
                    (geometry.height, geometry.width)
                } else {
                    (geometry.width, geometry.height)
                };
                let w = width_at(frame.1) as u32;
                let n = sw.div_ceil(w).min(sh.div_ceil(frame.1));
                if let (Some(width), Some(height)) = (w.checked_mul(n), frame.1.checked_mul(n))
                    && width <= limit[0]
                    && height <= limit[1]
                    && width.saturating_sub(sw) < base_w
                    && height.saturating_sub(sh) < base_h
                {
                    return center(width, height);
                }
            }
            _ => (),
        }
        let mut multiple = 0;
        if scale == Scale::WholeRows {
            // Test rounded widths, including those that fit by less than half a pixel.
            let mut upper = sh / frame.1;
            while multiple < upper {
                let mid = multiple + (upper - multiple).div_ceil(2);
                if width_at(mid * frame.1) <= f64::from(sw) {
                    multiple = mid;
                } else {
                    upper = mid - 1;
                }
            }
        }
        let (width, height) = if multiple > 0 {
            let height = multiple * frame.1;
            (width_at(height) as u32, height)
        } else if f64::from(sh) * aspect > f64::from(sw) {
            (sw, (f64::from(sw) / aspect).round().max(1.0) as u32)
        } else {
            (width_at(sh) as u32, sh)
        };
        center(width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Geometry = Geometry {
        width: 320,
        height: 240,
        aspect_ratio: None,
    };

    #[test]
    fn native_pixels_ignore_unused_bits_and_expand_channels() {
        let mut video = SoftwareVideo::default();
        for (format, bytes, expected) in [
            (
                PixelFormat::Xrgb1555,
                0xfc10_u16.to_ne_bytes().to_vec(),
                [255, 0, 132, 255],
            ),
            (
                PixelFormat::Rgb565,
                0x841f_u16.to_ne_bytes().to_vec(),
                [132, 130, 255, 255],
            ),
            (
                PixelFormat::Xrgb8888,
                0x01123456_u32.to_ne_bytes().to_vec(),
                [18, 52, 86, 255],
            ),
        ] {
            video.submit_frame(VideoFrame {
                data: &bytes,
                width: 1,
                height: 1,
                pitch: bytes.len(),
                format,
            });
            assert_eq!(video.take_upload(), Ok(Some((1, 1, expected.as_slice()))));
        }
    }

    #[test]
    fn repeats_preserve_pending_pixels_without_creating_another_upload() {
        let mut video = SoftwareVideo::default();
        assert!(video.supports_repeat());
        assert!(!video.repeat_frame());
        let mut data = [0, 0, 42, 255, 255];
        video.submit_frame(VideoFrame {
            data: &data,
            width: 1,
            height: 2,
            pitch: 3,
            format: PixelFormat::Rgb565,
        });
        data.fill(0);
        assert!(video.repeat_frame());
        let expected = [0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(video.take_upload(), Ok(Some((1, 2, expected.as_slice()))));
        assert!(video.repeat_frame());
        assert_eq!(video.take_upload(), Ok(None));
        assert_eq!(video.presentations(), 3);
    }

    #[test]
    fn resizing_replaces_pending_upload_and_reuses_storage() {
        let mut video = SoftwareVideo::default();
        let frame = VideoFrame {
            data: &[255; 16],
            width: 2,
            height: 2,
            pitch: 8,
            format: PixelFormat::Xrgb8888,
        };
        video.submit_frame(frame);
        let storage = video.pixels.bytes.as_ptr();
        video.submit_frame(VideoFrame {
            data: &[0; 8],
            height: 1,
            ..frame
        });
        assert_eq!(video.pixels.bytes.as_ptr(), storage);
        let expected = [0, 0, 0, 255, 0, 0, 0, 255];
        assert_eq!(video.take_upload(), Ok(Some((2, 1, expected.as_slice()))));
        video.submit_frame(frame);
        assert_eq!(video.take_upload(), Ok(Some((2, 2, [255; 16].as_slice()))));
    }

    #[test]
    fn invalid_layouts_and_oversized_output_fail_permanently() {
        let valid = VideoFrame {
            data: &[0; 4],
            width: 1,
            height: 2,
            pitch: 2,
            format: PixelFormat::Xrgb1555,
        };
        for invalid in [
            VideoFrame { width: 0, ..valid },
            VideoFrame { height: 0, ..valid },
            VideoFrame { pitch: 1, ..valid },
            VideoFrame { pitch: 3, ..valid },
            VideoFrame {
                pitch: usize::MAX,
                ..valid
            },
            VideoFrame {
                width: u32::MAX,
                height: u32::MAX,
                ..valid
            },
        ] {
            let mut video = SoftwareVideo::default();
            video.submit_frame(invalid);
            let error = video.check().unwrap_err();
            video.submit_frame(valid);
            assert_eq!(video.take_upload(), Err(error));
        }
        let mut video = SoftwareVideo::default();
        video.submit_frame(VideoFrame {
            width: 8192,
            height: 8193,
            pitch: 16384,
            ..valid
        });
        assert!(video.take_upload().unwrap_err().contains("256 MiB"));
    }

    #[test]
    fn fit_uses_base_geometry_or_display_override_not_frame_shape() {
        let surface = (1281, 720);
        let frame = (256, 224);
        assert_eq!(
            Viewport::fit(surface, frame, BASE, Scale::Fit),
            Some(Viewport {
                x: 160,
                y: 0,
                width: 960,
                height: 720
            })
        );
        let wide = Geometry {
            aspect_ratio: Some(2.0),
            ..BASE
        };
        assert_eq!(
            Viewport::fit(surface, frame, wide, Scale::Fit),
            Some(Viewport {
                x: 0,
                y: 39,
                width: 1281,
                height: 641
            })
        );
    }

    #[test]
    fn whole_rows_uses_largest_fitting_source_height_and_rounds_width() {
        let frame = (256, 224);
        assert_eq!(
            Viewport::fit((800, 720), frame, BASE, Scale::WholeRows),
            Some(Viewport {
                x: 101,
                y: 136,
                width: 597,
                height: 448
            })
        );
        assert_eq!(
            Viewport::fit((1000, 720), frame, BASE, Scale::WholeRows),
            Some(Viewport {
                x: 52,
                y: 24,
                width: 896,
                height: 672
            })
        );
        assert_eq!(
            Viewport::fit((200, 300), frame, BASE, Scale::WholeRows),
            Some(Viewport {
                x: 0,
                y: 75,
                width: 200,
                height: 150
            })
        );
    }

    #[test]
    fn aspect_and_pixel_grid_are_independent_across_resolution_changes() {
        let geometry = Geometry {
            width: 256,
            height: 224,
            aspect_ratio: Some(4.0 / 3.0),
        };
        let picture = |width, mode| {
            let v = Viewport::fit((640, 480), (width, 224), geometry, mode).unwrap();
            (v.x, v.y, v.width, v.height)
        };
        for width in [256, 512] {
            assert_eq!(picture(width, Scale::Fit), (0, 0, 640, 480));
            assert_eq!(picture(width, Scale::FitBase), (45, 0, 549, 480));
            assert_eq!(picture(width, Scale::WholeRows), (21, 16, 597, 448));
            assert_eq!(picture(width, Scale::CroppedBase), (-64, -96, 768, 672));
            // 3 * round(224 * 4/3) exceeds the screen by a whole base width.
            assert_eq!(picture(width, Scale::Cropped), (0, 0, 640, 480));
        }
        assert_eq!(picture(256, Scale::Native), (192, 128, 256, 224));
        assert_eq!(picture(256, Scale::Integer), (64, 16, 512, 448));
        assert_eq!(picture(512, Scale::Integer), (64, 128, 512, 224));
        assert_eq!(picture(512, Scale::Native), (64, 128, 512, 224));
    }

    #[test]
    fn overscale_can_leave_bars_and_small_surfaces_fall_back_to_fit() {
        let geometry = Geometry {
            width: 160,
            height: 144,
            aspect_ratio: None,
        };
        let picture = |surface, mode| {
            let v = Viewport::fit(surface, (160, 144), geometry, mode).unwrap();
            (v.x, v.y, v.width, v.height)
        };
        assert_eq!(picture((1280, 800), Scale::Cropped), (160, -32, 960, 864));
        assert_eq!(picture((721, 720), Scale::Cropped), (-39, 0, 800, 720));
        assert_eq!(picture((1280, 800), Scale::Fullscreen), (0, 0, 1280, 800));
        for mode in [Scale::Native, Scale::Integer, Scale::Cropped] {
            assert_eq!(picture((80, 80), mode), (0, 4, 80, 72));
        }
    }

    #[test]
    fn empty_dimensions_and_invalid_aspects_have_no_viewport() {
        let size = (640, 480);
        assert_eq!(Viewport::fit((0, 480), size, BASE, Scale::Fit), None);
        assert_eq!(Viewport::fit(size, (640, 0), BASE, Scale::Integer), None);
        for aspect_ratio in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let geometry = Geometry {
                aspect_ratio: Some(aspect_ratio),
                ..BASE
            };
            assert_eq!(Viewport::fit(size, size, geometry, Scale::Fit), None);
        }
    }
}
