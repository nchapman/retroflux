//! Optional thumbnails, generated only at a manual save, never per frame.
use std::sync::Arc;

use retroflux_runtime::StateSlots;
use retroflux_video::{FramePublisher, Rotation, Scale};

pub const SLOT_COUNT: u8 = 10;
const WIDTH: u32 = 256;
const HEIGHT: u32 = 224;

#[derive(Clone, Default)]
pub struct Slot {
    pub number: u8,
    pub preview: Preview,
}

#[derive(Clone, Default)]
pub enum Preview {
    #[default]
    Pending,
    Empty,
    Legacy,
    Unavailable,
    Image(u32, u32, Arc<[u8]>),
}

impl Preview {
    pub fn read(slots: &StateSlots, number: u8) -> Self {
        match slots.preview(number) {
            Ok(Some(bytes)) => Self::decode(&bytes).unwrap_or(Self::Unavailable),
            Ok(None) => Self::Legacy,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::Empty,
            Err(_) => Self::Unavailable,
        }
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (header, pixels) = bytes.split_first_chunk::<8>()?;
        let w = u32::from_le_bytes(header[..4].try_into().unwrap());
        let h = u32::from_le_bytes(header[4..].try_into().unwrap());
        if !(1..=WIDTH).contains(&w)
            || !(1..=HEIGHT).contains(&h)
            || pixels.len() != (w * h * 4) as usize
        {
            return None;
        }
        Some(Self::Image(w, h, pixels.into()))
    }
}

pub fn capture(video: &FramePublisher) -> Option<Vec<u8>> {
    let ((width, height, rgba), geometry) = video.snapshot()?;
    capture_rotated(width, height, rgba, geometry, video.rotation())
}

/// Encode an unfiltered game image, independent of the presentation backend.
pub fn capture_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    geometry: retroflux_core::Geometry,
) -> Option<Vec<u8>> {
    capture_rotated(width, height, rgba, geometry, Rotation::default())
}

pub(crate) fn capture_rotated(
    width: u32,
    height: u32,
    rgba: &[u8],
    geometry: retroflux_core::Geometry,
    rotation: Rotation,
) -> Option<Vec<u8>> {
    let (w, h) = rotation.size((width, height));
    let rect = rotation.fit(
        (WIDTH.min(w), HEIGHT.min(h)),
        (width, height),
        geometry,
        Scale::Fit,
    )?;
    let mut image = Vec::with_capacity(8 + (rect.width * rect.height * 4) as usize);
    image.extend(rect.width.to_le_bytes());
    image.extend(rect.height.to_le_bytes());
    rotation.append_rgba((width, height), rgba, (rect.width, rect.height), &mut image)?;
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};

    #[test]
    fn preview_follows_published_rotation_even_without_new_pixels() {
        let (mut publisher, mut display) = retroflux_video::frame_channel();
        let geometry = Geometry {
            width: 3,
            height: 2,
            aspect_ratio: None,
        };
        let source = [1u32, 2, 3, 4, 5, 6].map(u32::to_ne_bytes);
        publisher.submit_frame(VideoFrame {
            data: source.as_flattened(),
            width: 3,
            height: 2,
            pitch: 12,
            format: PixelFormat::Xrgb8888,
        });
        for (turns, expected) in [
            [1, 2, 3, 4, 5, 6],
            [3, 6, 2, 5, 1, 4],
            [6, 5, 4, 3, 2, 1],
            [4, 1, 5, 2, 6, 3],
        ]
        .into_iter()
        .enumerate()
        {
            assert!(publisher.set_rotation(turns as u32));
            assert!(publisher.publish(geometry).unwrap());
            display.latest().unwrap().0.take_upload().unwrap();
            assert!(publisher.set_rotation(0)); // not published yet
            let bytes = capture(&publisher).unwrap();
            let Preview::Image(w, h, rgba) = Preview::decode(&bytes).unwrap() else {
                panic!()
            };
            assert_eq!((w, h), if turns % 2 == 0 { (3, 2) } else { (2, 3) });
            assert_eq!(
                rgba.as_ref(),
                expected.map(|b| [0, 0, b, 255]).as_flattened()
            );
        }
        assert!(publisher.set_rotation(1));
        assert!(
            publisher
                .publish(Geometry {
                    aspect_ratio: Some(1. / 3.),
                    ..geometry
                })
                .unwrap()
        );
        let bytes = capture(&publisher).unwrap();
        assert!(matches!(
            Preview::decode(&bytes),
            Some(Preview::Image(1, 3, _))
        ));
    }

    #[test]
    fn capture_requires_tightly_packed_rows_before_scaling() {
        let geometry = Geometry {
            width: 3,
            height: 1,
            aspect_ratio: None,
        };
        assert!(capture_rgba(3, 1, &[0; 11], geometry).is_none());
        assert!(capture_rgba(u32::MAX, 2, &[], geometry).is_none());
        let rgba = [7; 12];
        let bytes = capture_rgba(3, 1, &rgba, geometry).unwrap();
        assert_eq!(&bytes[8..], &rgba);
    }

    #[test]
    fn only_published_pixels_are_captured_even_after_display_consumption() {
        let (mut publisher, mut display) = retroflux_video::frame_channel();
        assert!(capture(&publisher).is_none());
        publisher.submit_frame(VideoFrame {
            data: &0xf800u16.to_ne_bytes(),
            width: 1,
            height: 1,
            pitch: 2,
            format: PixelFormat::Rgb565,
        });
        assert!(capture(&publisher).is_none());
        publisher
            .publish(Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            })
            .unwrap();
        display.latest().unwrap().0.take_upload().unwrap();
        let bytes = capture(&publisher).unwrap();
        let Some(Preview::Image(1, 1, pixels)) = Preview::decode(&bytes) else {
            panic!()
        };
        assert_eq!(&*pixels, &[255, 0, 0, 255]);
        assert!(Preview::decode(&bytes[..11]).is_none());
        assert!(Preview::decode(&[255; 12]).is_none());
    }
}
