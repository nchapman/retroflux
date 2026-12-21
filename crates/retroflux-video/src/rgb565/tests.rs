use retroflux_core::{PixelFormat, VideoFrame, VideoSink};

use super::*;

const SQUARE: Geometry = Geometry {
    width: 2,
    height: 2,
    aspect_ratio: None,
};
const PAD: u16 = 0xdead;

fn image() -> SoftwareVideo {
    let mut video = SoftwareVideo::default();
    let data = [0xf800u16, 0x07e0, PAD, 0x001f, 0xffff].map(u16::to_ne_bytes);
    video.submit_frame(VideoFrame {
        data: data.as_flattened(),
        width: 2,
        height: 2,
        pitch: 6,
        format: PixelFormat::Rgb565,
    });
    video
}

#[test]
fn surface_validates_layout_and_clears_only_visible_pixels() {
    let mut pixels = [PAD; 9];
    for (size, stride) in [
        ((0, 1), 1),
        ((1, 0), 1),
        ((3, 2), 2),
        ((2, 3), 4),
        ((1, 2), usize::MAX),
        ((1, 3), usize::MAX),
    ] {
        assert!(Rgb565::new(size, &mut pixels, stride).is_err());
    }
    Rgb565::new((2, 2), &mut pixels, 3).unwrap().clear();
    assert_eq!(pixels, [0, 0, PAD, 0, 0, PAD, PAD, PAD, PAD]);
}

#[test]
fn repeats_redraw_into_fresh_pitched_rows_with_centered_bars() {
    let mut video = image();
    for _ in 0..2 {
        let mut pixels = [PAD; 34]; // 6x5, stride 7, no final padding
        Rgb565::new((6, 5), &mut pixels, 7)
            .unwrap()
            .video(&mut video, SQUARE, Scale::Integer, false)
            .unwrap();
        let [r, g, b, w] = [0xf800, 0x07e0, 0x001f, 0xffff];
        assert_eq!(&pixels[..7], &[0, r, r, g, g, 0, PAD]);
        assert_eq!(&pixels[7..14], &pixels[..7]);
        assert_eq!(&pixels[14..21], &[0, b, b, w, w, 0, PAD]);
        assert_eq!(&pixels[21..28], &pixels[14..21]);
        assert_eq!(&pixels[28..], &[0; 6]);
        assert_eq!(video.take_upload(), Ok(None));
        assert!(video.repeat_frame());
    }
}

#[test]
fn nearest_samples_centers_at_integer_fractional_and_reduced_widths() {
    for src_width in 1..=17 {
        let src: Vec<_> = (0..src_width).map(|i| [i as u8 * 8, 0, 0, 255]).collect();
        for width in 1..=100 {
            let mut dst = vec![PAD; width];
            scale_row(&src, &mut dst, pack);
            for (x, &pixel) in dst.iter().enumerate() {
                let sample = (2 * x + 1) * src_width / (2 * width);
                assert_eq!(pixel, (sample as u16) << 11);
            }
        }
    }
}

#[test]
fn aspect_override_and_scanlines_follow_viewport_relative_pixel_centers() {
    let mut video = image();
    let mut pixels = [PAD; 12];
    let tall = Geometry {
        aspect_ratio: Some(0.5),
        ..SQUARE
    };
    Rgb565::new((2, 6), &mut pixels, 2)
        .unwrap()
        .video(&mut video, tall, Scale::Fit, true)
        .unwrap();
    // At 2x, phases 1/4 and 3/4 alternate full brightness and 0.88.
    assert_eq!(
        pixels,
        [
            0, 0, 0xf800, 0x07e0, 0xe000, 0x0700, 0x001f, 0xffff, 0x001c, 0xe71c, 0, 0
        ]
    );
    let mut tiny = [0];
    Rgb565::new((1, 1), &mut tiny, 1)
        .unwrap()
        .video(&mut video, SQUARE, Scale::Fit, true)
        .unwrap();
    assert_eq!(tiny, [0xffff]); // center tie selects bottom right; effect faded out
}

#[test]
fn notice_is_opaque_and_leaves_background_and_padding_alone() {
    let mut pixels = [PAD; 33 * 40];
    let mut surface = Rgb565::new((32, 40), &mut pixels, 33).unwrap();
    surface.notification("").unwrap();
    assert!(surface.pixels.iter().all(|&p| p == PAD));
    surface.notification("A").unwrap();
    assert_eq!(pixels[10 * 33 + 8], 0);
    assert_eq!(
        &pixels[14 * 33 + 12..14 * 33 + 18],
        &[0, 0, 0xffff, 0xffff, 0xffff, 0xffff]
    );
    for row in pixels.chunks(33) {
        assert_eq!(&row[..8], &[PAD; 8]);
        assert_eq!(&row[26..], &[PAD; 7]);
    }
    Rgb565::new((1, 1), &mut pixels, 1)
        .unwrap()
        .notification(&"A".repeat(100))
        .unwrap();
    assert_ne!(pixels[0], PAD);
}

#[test]
fn missing_invalid_and_failed_frames_leave_destination_untouched() {
    let mut pixels = [PAD; 4];
    let mut surface = Rgb565::new((2, 2), &mut pixels, 2).unwrap();
    let mut video = SoftwareVideo::default();
    assert!(
        surface
            .video(&mut video, SQUARE, Scale::Fit, false)
            .is_err()
    );
    let mut video = image();
    let invalid = Geometry {
        aspect_ratio: Some(f32::NAN),
        ..SQUARE
    };
    assert!(
        surface
            .video(&mut video, invalid, Scale::Fit, false)
            .is_err()
    );
    video.submit_frame(VideoFrame {
        data: &[],
        width: 2,
        height: 2,
        pitch: 4,
        format: PixelFormat::Rgb565,
    });
    assert_eq!(
        surface.video(&mut video, SQUARE, Scale::Fit, false),
        video.check()
    );
    assert_eq!(pixels, [PAD; 4]);
}
