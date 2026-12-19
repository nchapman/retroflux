use std::time::Instant;

use triple_buffer::{Input, Output, TripleBuffer};

use super::*;

#[cfg(test)]
mod tests;

type Slot = Option<(SoftwareVideo, Geometry, Option<FrameTiming>)>;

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
    let publisher = FramePublisher {
        input,
        latest: SoftwareVideo::default(),
        spare: Default::default(),
        geometry: None,
        dirty: false,
        sequence: 0,
    };
    (publisher, FrameReceiver { output })
}

/// Converts core callbacks immediately and publishes at the end of a step.
pub struct FramePublisher {
    input: Input<Slot>,
    latest: SoftwareVideo,
    spare: [Arc<Vec<u8>>; 2],
    geometry: Option<Geometry>,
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
        let empty = latest.pending.is_none();
        #[cfg(feature = "gpu")]
        let empty = empty && latest.texture.is_none();
        if empty || (!self.dirty && self.geometry == Some(geometry)) {
            return Ok(false);
        }
        let video = SoftwareVideo {
            #[cfg(feature = "gpu")]
            texture: latest.texture.clone(),
            rgba: Arc::clone(&latest.rgba),
            pending: latest.pending,
            presentations: latest.presentations,
            error: None,
        };
        self.sequence += 1;
        let timing = sampled.map(|sampled| FrameTiming {
            sequence: self.sequence,
            sampled,
            published: Instant::now(),
        });
        *self.input.input_buffer_mut() = Some((video, geometry, timing));
        self.input.publish();
        // Release the recycled slot's reference immediately. Only the visible
        // and waiting slots can now pin buffers, leaving one free to write.
        *self.input.input_buffer_mut() = None;
        self.geometry = Some(geometry);
        self.dirty = false;
        Ok(true)
    }

    /// Borrow the last published pixels and display geometry for a snapshot.
    /// A frame in progress is not yet associated with its final geometry.
    pub fn snapshot(&self) -> Option<(Upload<'_>, Geometry)> {
        if self.dirty {
            return None;
        }
        #[cfg(feature = "gpu")]
        if let Some(frame) = &self.latest.texture {
            return Some((
                (
                    frame.texture.width(),
                    frame.texture.height(),
                    frame.pixels()?,
                ),
                self.geometry?,
            ));
        }
        let (width, height) = self.latest.pending?;
        Some(((width, height, &self.latest.rgba), self.geometry?))
    }

    /// Count submissions and accepted repeats, including coalesced callbacks.
    pub fn presentations(&self) -> usize {
        self.latest.presentations()
    }
}

impl VideoSink for FramePublisher {
    fn submit_frame(&mut self, frame: VideoFrame<'_>) {
        // Multiple submissions in one step overwrite the same unpublished image.
        if !self.dirty
            && Arc::strong_count(&self.latest.rgba) > 1
            && let Some(free) = self
                .spare
                .iter_mut()
                .find(|rgba| Arc::strong_count(rgba) == 1)
        {
            std::mem::swap(&mut self.latest.rgba, free);
        }
        self.latest.submit_frame(frame);
        self.dirty = true;
    }

    #[cfg(feature = "gpu")]
    fn submit_external(&mut self, resource: &dyn std::any::Any) -> bool {
        let Some(frame) = resource.downcast_ref::<retroflux_gpu::Frame>() else {
            return false;
        };
        self.latest.texture = Some(frame.clone());
        self.latest.pending = None;
        self.latest.presentations += 1;
        self.dirty = true;
        true
    }

    fn supports_repeat(&self) -> bool {
        true
    }

    fn repeat_frame(&mut self) -> bool {
        #[cfg(feature = "gpu")]
        if self.latest.texture.is_some() {
            self.latest.presentations += 1;
            return true;
        }
        self.latest.repeat_frame()
    }
}

/// The presentation side of a frame channel.
pub struct FrameReceiver {
    output: Output<Slot>,
}

impl FrameReceiver {
    #[cfg(feature = "gpu")]
    pub(crate) fn has_frame(&self) -> bool {
        self.output.output_buffer().is_some() || self.output.updated()
    }

    /// Keep the current video and its upload state until a newer publication arrives.
    pub fn latest(&mut self) -> Option<(&mut SoftwareVideo, Geometry)> {
        self.output.update();
        let (video, geometry, _) = self.output.output_buffer_mut().as_mut()?;
        Some((video, *geometry))
    }

    /// Timing for the last [Self::latest] selection. Never advances to a newer frame.
    pub fn timing(&self) -> Option<FrameTiming> {
        self.output.output_buffer().as_ref()?.2
    }
}
