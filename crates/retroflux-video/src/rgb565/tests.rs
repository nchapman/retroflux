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
    let mut scaler = Rgb565Scaler::default();
    for _ in 0..2 {
        let mut pixels = [PAD; 34]; // 6x5, stride 7, no final padding
        Rgb565::new((6, 5), &mut pixels, 7)
            .unwrap()
            .video(&mut video, SQUARE, Scale::Integer, &mut scaler)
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
fn exact_and_near_native_surfaces_match_streamed_rows_across_resizes() {
    let mut scaler = Rgb565Scaler::default();
    let mut video = SoftwareVideo::default();
    let data: Vec<_> = (0..640 * 480u32)
        .map(|i| (i as u16).wrapping_mul(3793).to_ne_bytes())
        .collect();
    video.submit_frame(VideoFrame {
        width: 640,
        height: 480,
        format: PixelFormat::Rgb565,
        pitch: 1280,
        data: data.as_flattened(),
    });
    for size in [(752, 560), (640, 480), (1280, 1440), (752, 560)] {
        let (w, h) = (size.0 as usize, size.1 as usize);
        let mut pixels = vec![PAD; (w + 1) * h];
        Rgb565::new(size, &mut pixels, w + 1)
            .unwrap()
            .video(&mut video, SQUARE, Scale::Fullscreen, &mut scaler)
            .unwrap();
        let mut rows = pixels.chunks_exact(w + 1).rev();
        scaler
            .rows_bottom_up(
                size,
                &mut video,
                SQUARE,
                Scale::Fullscreen,
                |line, count| {
                    for _ in 0..count {
                        let row = rows.next().unwrap();
                        assert_eq!(line, &row[..w]);
                        assert_eq!(row[w], PAD);
                    }
                },
            )
            .unwrap();
        assert_eq!(rows.len(), 0);
    }
}

#[test]
fn cropping_keeps_the_original_sampling_grid_and_row_padding() {
    let mut video = SoftwareVideo::default();
    let data = [0xf800u16, 0x07e0, 0x001f, 0xffff, 0x0000, 0xffe0].map(u16::to_ne_bytes);
    video.submit_frame(VideoFrame {
        data: data.as_flattened(),
        width: 3,
        height: 2,
        pitch: 6,
        format: PixelFormat::Rgb565,
    });
    // Leave room for a two-pixel crop in either orientation under the base-size guard.
    let geometry = Geometry {
        width: 6,
        height: 4,
        aspect_ratio: None,
    };
    let mut scaler = Rgb565Scaler::default();
    for turn in 0..4 {
        video.set_rotation(turn);
        let rotation = video.rotation();
        let mut render = |size| {
            let (w, h) = rotation.size(size);
            let mut pixels = vec![PAD; ((w + 1) * h) as usize];
            Rgb565::new((w, h), &mut pixels, (w + 1) as usize)
                .unwrap()
                .video(&mut video, geometry, Scale::Cropped, &mut scaler)
                .unwrap();
            pixels
                .chunks_exact((w + 1) as usize)
                .map(|row| {
                    assert_eq!(row[w as usize], PAD);
                    row[..w as usize].to_vec()
                })
                .collect::<Vec<_>>()
        };
        let full = render((9, 6));
        let clipped = render((7, 5));
        let (x, y) = rotation.size((1, 0));
        for (row, expected) in clipped.iter().zip(&full[y as usize..]) {
            assert_eq!(row, &expected[x as usize..][..row.len()]);
        }
    }
}

#[test]
fn packed_and_rgba_handoffs_match_for_all_colors_and_fractional_scaling() {
    let data: Vec<_> = (0..=u16::MAX).map(u16::to_ne_bytes).collect();
    let render = |packed, size| {
        let (mut tx, mut rx) = crate::frame_channel();
        if packed {
            rx.prefer_rgb565();
        }
        tx.submit_frame(VideoFrame {
            data: data.as_flattened(),
            width: 256,
            height: 256,
            pitch: 512,
            format: PixelFormat::Rgb565,
        });
        tx.publish(SQUARE).unwrap();
        let mut out = vec![PAD; size * size];
        let mut surface = Rgb565::new((size as u32, size as u32), &mut out, size).unwrap();
        let (video, geometry) = rx.latest().unwrap();
        surface
            .video(video, geometry, Scale::Fit, &mut Rgb565Scaler::default())
            .unwrap();
        assert_eq!(video.take_upload(), Ok(None));
        out
    };
    for size in [256, 533] {
        assert_eq!(render(true, size), render(false, size));
    }
}

#[test]
fn fractional_coverage_matches_pixel_areas_and_reductions_keep_center_ties() {
    let mut scaler = Rgb565Scaler::default();
    // Change source widths without resizing the target, and vice versa.
    for width in 1..=100u32 {
        for n in [17].into_iter().chain(1..=17u32) {
            let src: Vec<_> = (0..n)
                .map(|i| if i % 2 == 0 { 0u16 } else { 0xffff }.to_ne_bytes())
                .collect();
            let mut video = SoftwareVideo::default();
            video.submit_frame(VideoFrame {
                width: n,
                height: 1,
                pitch: 2 * n as usize,
                format: PixelFormat::Rgb565,
                data: src.as_flattened(),
            });
            let mut dst = vec![PAD; width as usize];
            Rgb565::new((width, 1), &mut dst, width as usize)
                .unwrap()
                .video(&mut video, SQUARE, Scale::Fullscreen, &mut scaler)
                .unwrap();
            for (x, &pixel) in (0..width).zip(&dst) {
                if width < n || width.is_multiple_of(n) {
                    let i = (2 * x + 1) * n / (2 * width);
                    assert_eq!(pixel, u16::from_ne_bytes(src[i as usize]));
                    continue;
                }
                let white = (x * n..(x + 1) * n)
                    .filter(|i| (i / width) % 2 == 1)
                    .count() as u32;
                for (actual, max) in [(pixel >> 11, 31), (pixel >> 5 & 63, 63), (pixel & 31, 31)] {
                    let expected = (white * max + n / 2) / n;
                    assert!(expected.abs_diff(actual.into()) <= 1, "x={x} {n}->{width}");
                }
            }
        }
    }
}

#[test]
fn area_boundaries_mix_on_both_axes_without_filtering_the_retained_frame() {
    let mut video = image();
    let mut scaler = Rgb565Scaler::default();
    for (turn, first) in [(0, 0xf800), (1, 0x07e0), (2, 0xffff), (3, 0x001f)] {
        video.set_rotation(turn);
        let mut out = [PAD; 11];
        Rgb565::new((3, 3), &mut out, 4)
            .unwrap()
            .video(&mut video, SQUARE, Scale::Fit, &mut scaler)
            .unwrap();
        assert_eq!(out[0], first);
        assert_eq!(out[5], 0x8410); // equal shares of red, green, blue and white
        assert_eq!((out[3], out[7]), (PAD, PAD));
        if turn == 0 {
            assert_eq!(
                out,
                [
                    0xf800, 0x8400, 0x07e0, PAD, 0x8010, 0x8410, 0x87f0, PAD, 0x001f, 0x841f,
                    0xffff
                ]
            );
        }
    }
    let (w, h, original) = video.take_upload_if_needed(true).unwrap().unwrap();
    assert_eq!((w, h), (2, 2));
    assert_eq!(
        original,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255
        ]
    );
}

#[test]
fn fractional_crop_matches_a_slice_of_the_unclipped_span_kernel() {
    let mut scaler = Rgb565Scaler::default();
    let mut video = SoftwareVideo::default();
    let source: Vec<_> = (0..15u16)
        .map(|i| i.wrapping_mul(19871).to_ne_bytes())
        .collect();
    video.submit_frame(VideoFrame {
        width: 5,
        height: 3,
        pitch: 10,
        format: PixelFormat::Rgb565,
        data: source.as_flattened(),
    });
    let geometry = Geometry {
        width: 5,
        height: 3,
        aspect_ratio: Some(4. / 3.),
    };
    for turn in [0, 2] {
        video.set_rotation(turn);
        let mut full = [PAD; 12 * 9];
        let mut crop = [PAD; 9 * 7];
        Rgb565::new((12, 9), &mut full, 12)
            .unwrap()
            .video(&mut video, geometry, Scale::Fullscreen, &mut scaler)
            .unwrap();
        Rgb565::new((9, 7), &mut crop, 9)
            .unwrap()
            .video(&mut video, geometry, Scale::Cropped, &mut scaler)
            .unwrap();
        for (row, reference) in crop
            .as_chunks::<9>()
            .0
            .iter()
            .zip(&full.as_chunks::<12>().0[1..])
        {
            assert_eq!(row, &reference[1..10]);
        }
    }
}

#[test]
fn aspect_override_preserves_viewport_relative_pixel_centers() {
    let mut scaler = Rgb565Scaler::default();
    let mut video = image();
    let mut pixels = [PAD; 12];
    let tall = Geometry {
        aspect_ratio: Some(0.5),
        ..SQUARE
    };
    Rgb565::new((2, 6), &mut pixels, 2)
        .unwrap()
        .video(&mut video, tall, Scale::Fit, &mut scaler)
        .unwrap();
    assert_eq!(
        pixels,
        [
            0, 0, 0xf800, 0x07e0, 0xf800, 0x07e0, 0x001f, 0xffff, 0x001f, 0xffff, 0, 0
        ]
    );
    let mut tiny = [0];
    Rgb565::new((1, 1), &mut tiny, 1)
        .unwrap()
        .video(&mut video, SQUARE, Scale::Fit, &mut scaler)
        .unwrap();
    assert_eq!(tiny, [0xffff]); // center tie selects bottom right
}

#[test]
#[ignore = "throughput measurement; run in release mode with --ignored --nocapture"]
fn benchmark_rgb565_fit() {
    use std::{hint::black_box, time::Instant};

    let (mut tx, mut rx) = crate::frame_channel();
    rx.prefer_rgb565();
    let geometry = Geometry {
        width: 160,
        height: 144,
        aspect_ratio: Some(160.0 / 144.0),
    };
    let data: Vec<_> = (0..160 * 144)
        .map(|i: u16| i.wrapping_mul(3793).to_ne_bytes())
        .collect();
    let frame = VideoFrame {
        data: data.as_flattened(),
        width: 160,
        height: 144,
        pitch: 320,
        format: PixelFormat::Rgb565,
    };
    for size in [(640, 480), (752, 560)] {
        let mut pixels = vec![0; (size.0 * size.1) as usize];
        let mut surface = Rgb565::new(size, &mut pixels, size.0 as usize).unwrap();
        let mut scaler = Rgb565Scaler::default();
        let mut step = || {
            tx.submit_frame(black_box(frame));
            tx.publish(geometry).unwrap();
            let (video, geometry) = rx.latest().unwrap();
            surface
                .video(video, geometry, Scale::Fit, &mut scaler)
                .unwrap();
            black_box(&surface);
        };
        for _ in 0..10 {
            step();
        }
        let start = Instant::now();
        for _ in 0..1800 {
            step();
        }
        println!(
            "160x144 RGB565 -> {}x{} Fit including handoff: {:.1} µs/frame",
            size.0,
            size.1,
            start.elapsed().as_secs_f64() * 1e6 / 1800.0
        );
    }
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
    let mut scaler = Rgb565Scaler::default();
    let mut pixels = [PAD; 4];
    let mut surface = Rgb565::new((2, 2), &mut pixels, 2).unwrap();
    let mut video = SoftwareVideo::default();
    assert!(
        surface
            .video(&mut video, SQUARE, Scale::Fit, &mut scaler)
            .is_err()
    );
    let mut video = image();
    let invalid = Geometry {
        aspect_ratio: Some(f32::NAN),
        ..SQUARE
    };
    assert!(
        surface
            .video(&mut video, invalid, Scale::Fit, &mut scaler)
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
        surface.video(&mut video, SQUARE, Scale::Fit, &mut scaler),
        video.check()
    );
    assert_eq!(pixels, [PAD; 4]);
}

#[test]
fn rotation_only_publications_redraw_packed_and_converted_frames() {
    let geometry = Geometry {
        width: 3,
        height: 2,
        aspect_ratio: None,
    };
    for packed in [false, true] {
        let (mut tx, mut rx) = crate::frame_channel();
        if packed {
            rx.prefer_rgb565();
        }
        let data = [1u16, 2, 3, PAD, 4, 5, 6].map(u16::to_ne_bytes);
        tx.submit_frame(VideoFrame {
            data: data.as_flattened(),
            width: 3,
            height: 2,
            pitch: 8,
            format: PixelFormat::Rgb565,
        });
        let mut scaler = Rgb565Scaler::default();
        for (turns, expected) in [
            [1, 2, 3, 4, 5, 6],
            [3, 6, 2, 5, 1, 4],
            [6, 5, 4, 3, 2, 1],
            [4, 1, 5, 2, 6, 3],
        ]
        .into_iter()
        .enumerate()
        {
            let turns = turns as u32;
            assert!(tx.set_rotation(turns));
            assert!(tx.publish(geometry).unwrap());
            assert!(tx.set_rotation(turns + 4));
            assert!(!tx.publish(geometry).unwrap());
            let (video, mode) = rx.latest().unwrap();
            assert_eq!(video.rotation(), tx.rotation());
            let size = video.rotation().size((3, 2));
            let mut pixels = [PAD; 6];
            Rgb565::new(size, &mut pixels, size.0 as usize)
                .unwrap()
                .video(video, mode, Scale::Fit, &mut scaler)
                .unwrap();
            assert_eq!(pixels, expected);
        }
        assert_eq!(tx.presentations(), 1);
    }
}
