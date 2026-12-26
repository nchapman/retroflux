use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use triple_buffer::{Input, Output, TripleBuffer};

use super::*;

#[cfg(test)]
mod tests;

// No publication yet is different from an explicit request to clear a
// previous display image. A clear must still draw black and any overlays.
type Slot = Option<(Option<SoftwareVideo>, Geometry, Option<FrameTiming>)>;

/// Host timestamps travel in the same slot as the image, even when a slow
/// consumer skips publications. These are not GPU or display timestamps.
#[derive(Debug, Clone, Copy)]
pub struct FrameTiming {
    /// One-based channel publication number, not a count of core callbacks.
    pub sequence: u64,
    /// Start of host input sampling for the step that published this image.
    pub sampled: Instant,
    /// Just before handing off the completed frame.
    pub published: Instant,
}

/// A single producer and consumer exchanging only the newest complete frame.
///
/// Give the publisher to the core as its video sink. Publish after each step
/// with the final accepted geometry. The receiver can hold an upload through
/// a blocking draw without delaying the producer. Intermediate images may
/// be skipped; this is a display channel, not a recorder.
///
/// No window system or GPU is required (disable the default `gpu` feature).
///
/// ```
/// use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
/// use retroflux_video::frame_channel;
///
/// let (mut video, mut display) = frame_channel();
/// let worker = std::thread::spawn(move || {
///     // Normally submitted inside a core step.
///     video.submit_frame(VideoFrame {
///         data: &0xf800u16.to_ne_bytes(), width: 1, height: 1, pitch: 2,
///         format: PixelFormat::Rgb565,
///     });
///     video.publish(Geometry { width: 1, height: 1, aspect_ratio: None }).unwrap();
/// });
/// worker.join().unwrap();
/// // On any display's own redraw schedule:
/// let (image, geometry) = display.latest().unwrap();
/// let (width, height, rgba) = image.take_upload().unwrap().unwrap();
/// assert_eq!(rgba, [255, 0, 0, 255]);
/// ```
pub fn frame_channel() -> (FramePublisher, FrameReceiver) {
    let (input, output) = TripleBuffer::default().split();
    let prefer_rgb565 = Arc::new(AtomicBool::new(false));
    let publisher = FramePublisher {
        prefer_rgb565: prefer_rgb565.clone(),
        input,
        latest: SoftwareVideo::default(),
        spare: Default::default(),
        geometry: None,
        rotation: Default::default(),
        dirty: false,
        sequence: 0,
    };
    (
        publisher,
        FrameReceiver {
            output,
            prefer_rgb565,
        },
    )
}

/// Copies core callbacks immediately and publishes at the end of a step.
pub struct FramePublisher {
    input: Input<Slot>,
    latest: SoftwareVideo,
    spare: [Arc<Pixels>; 2],
    prefer_rgb565: Arc<AtomicBool>,
    geometry: Option<Geometry>,
    rotation: crate::Rotation,
    dirty: bool,
    sequence: u64,
}

impl FramePublisher {
    /// Publish new pixels or a change in how the last image should be displayed.
    pub fn publish(&mut self, geometry: Geometry) -> Result<bool, &'static str> {
        self.publish_inner(geometry, None)
    }

    /// Like [Self::publish], attaching the sampling start to a completed publication.
    pub fn publish_sampled(
        &mut self,
        geometry: Geometry,
        sampled: Instant,
    ) -> Result<bool, &'static str> {
        self.publish_inner(geometry, Some(sampled))
    }

    fn publish_inner(
        &mut self,
        geometry: Geometry,
        sampled: Option<Instant>,
    ) -> Result<bool, &'static str> {
        let latest = &self.latest;
        latest.check()?;
        let empty = latest.dimensions.is_none() && latest.external.is_none();
        if empty
            || (!self.dirty && self.geometry == Some(geometry) && self.rotation == latest.rotation)
        {
            return Ok(false);
        }
        self.sequence += 1;
        let timing = sampled.map(|sampled| FrameTiming {
            sequence: self.sequence,
            sampled,
            published: Instant::now(),
        });
        self.rotation = latest.rotation;
        self.send(Some(latest.clone()), geometry, timing);
        self.geometry = Some(geometry);
        self.dirty = false;
        Ok(true)
    }

    /// Retire the previous timeline after a successful reset or restore.
    /// Do not count this as a core frame or allow it to be repeated or saved.
    pub fn invalidate(&mut self) {
        // A later publication can overtake the empty slot before selection.
        #[cfg(feature = "gpu")]
        {
            self.latest.identity = FrameIdentity::default();
        }
        self.latest.dimensions = None;
        self.latest.external = None;
        self.latest.pending = false;
        self.dirty = false;
        if let Some(geometry) = self.geometry.take() {
            self.send(None, geometry, None);
        }
    }

    fn send(
        &mut self,
        video: Option<SoftwareVideo>,
        geometry: Geometry,
        timing: Option<FrameTiming>,
    ) {
        *self.input.input_buffer_mut() = Some((video, geometry, timing));
        self.input.publish();
        // Release the recycled slot's reference immediately. Only the visible
        // and waiting slots can now pin buffers, leaving one free to write.
        *self.input.input_buffer_mut() = None;
    }

    /// Orientation paired with the last published snapshot, not a pending change.
    pub fn rotation(&self) -> crate::Rotation {
        self.rotation
    }

    /// Borrow the last published pixels and display geometry for a snapshot.
    /// A frame in progress is not yet associated with its final geometry.
    pub fn snapshot(&self) -> Option<(Upload<'_>, Geometry)> {
        if self.dirty {
            return None;
        }
        #[cfg(feature = "gpu")]
        if let Some(External::Gpu(frame)) = &self.latest.external {
            return Some((
                (
                    frame.texture.width(),
                    frame.texture.height(),
                    frame.pixels()?,
                ),
                self.geometry?,
            ));
        }
        let (width, height) = self.latest.dimensions?;
        Some(((width, height, self.latest.pixels.rgba()?), self.geometry?))
    }

    /// Pin the completed texture and its published geometry for worker-side capture.
    /// As with [`Self::snapshot`], don't pair a pending image with old geometry.
    #[cfg(feature = "gles")]
    pub fn snapshot_gles(&self) -> Option<(GlesFrame, Geometry)> {
        if self.dirty {
            return None;
        }
        Some((self.latest.gles_frame()?.clone(), self.geometry?))
    }

    /// Count submissions and accepted repeats, including coalesced callbacks.
    pub fn presentations(&self) -> usize {
        self.latest.presentations()
    }
}

impl VideoSink for FramePublisher {
    fn set_rotation(&mut self, turns: u32) -> bool {
        self.latest.set_rotation(turns)
    }

    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        // Multiple submissions in one step overwrite the same unpublished image.
        if !self.dirty
            && Arc::strong_count(&self.latest.pixels) > 1
            && let Some(free) = self
                .spare
                .iter_mut()
                .find(|pixels| Arc::strong_count(pixels) == 1)
        {
            std::mem::swap(&mut self.latest.pixels, free);
        }
        self.latest.prefer_rgb565 = self.prefer_rgb565.load(Ordering::Relaxed);
        self.latest.submit_frame(frame);
        self.dirty = true;
    }

    #[cfg(any(feature = "gpu", feature = "gles"))]
    fn submit_external(&mut self, resource: &dyn std::any::Any) -> bool {
        let Some(frame) = External::from_resource(resource) else {
            return false;
        };
        self.latest.external = Some(frame);
        #[cfg(feature = "gpu")]
        {
            self.latest.identity.content = FrameIdentity::next();
        }
        self.latest.dimensions = None;
        self.latest.pending = false;
        self.latest.presentations += 1;
        self.dirty = true;
        true
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        self.latest.repeat_frame()
    }
}

/// The presentation side of a frame channel.
pub struct FrameReceiver {
    output: Output<Slot>,
    prefer_rgb565: Arc<AtomicBool>,
}

impl FrameReceiver {
    /// Keep future RGB565 submissions packed until an RGBA upload or snapshot
    /// is requested. Existing publications and other formats are unaffected.
    pub fn prefer_rgb565(&self) {
        self.prefer_rgb565.store(true, Ordering::Relaxed);
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn has_frame(&self) -> bool {
        self.output.output_buffer().is_some() || self.output.updated()
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn select(&mut self) -> Option<(Option<&mut SoftwareVideo>, Geometry)> {
        self.output.update();
        let (video, geometry, _) = self.output.output_buffer_mut().as_mut()?;
        Some((video.as_mut(), *geometry))
    }

    /// Keep the current video and its upload state until a new picture or invalidation.
    pub fn latest(&mut self) -> Option<(&mut SoftwareVideo, Geometry)> {
        self.latest_timed()
            .map(|(video, geometry, _)| (video, geometry))
    }

    /// Select the image and its timestamps together, even if the producer
    /// publishes another frame while the renderer borrows the pixels.
    pub fn latest_timed(&mut self) -> Option<(&mut SoftwareVideo, Geometry, Option<FrameTiming>)> {
        self.output.update();
        let (video, geometry, timing) = self.output.output_buffer_mut().as_mut()?;
        Some((video.as_mut()?, *geometry, *timing))
    }

    /// Timing for the last [Self::latest] selection. Never advances to a newer frame.
    pub fn timing(&self) -> Option<FrameTiming> {
        self.output.output_buffer().as_ref()?.2
    }
}
