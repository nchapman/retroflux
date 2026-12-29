use super::*;

const BASE: Geometry = Geometry {
    width: 1,
    height: 1,
    aspect_ratio: None,
};
const WIDE: Geometry = Geometry {
    aspect_ratio: Some(2.0),
    ..BASE
};

fn submit(sink: &mut dyn VideoSink, blue: u8) {
    sink.submit_frame(VideoFrame {
        data: &u32::from(blue).to_ne_bytes(),
        width: 1,
        height: 1,
        pitch: 4,
        format: PixelFormat::Xrgb8888,
    });
}

fn receive(receiver: &mut FrameReceiver, expected: Geometry, blue: u8) {
    let (video, geometry) = receiver.latest().unwrap();
    assert_eq!(geometry, expected);
    let pixel = [0, 0, blue, 255];
    assert_eq!(video.take_upload(), Ok(Some((1, 1, pixel.as_slice()))));
}

#[cfg(feature = "gles")]
#[test]
fn five_texture_pool_covers_stalled_display_and_multiple_callbacks_per_step() {
    let (mut tx, mut rx) = frame_channel();
    let mut slots = [1, 2, 3, 4, 5].map(|id| Arc::new(std::num::NonZeroU32::new(id).unwrap()));
    let mut send = |tx: &mut FramePublisher| {
        let texture = slots
            .iter_mut()
            .find_map(|id| {
                Arc::get_mut(id)?;
                Some(id.clone())
            })
            .expect("a writable slot");
        assert!(tx.submit_external(&GlesFrame {
            texture,
            size: (1, 1),
            bottom_left: true,
            ready: None,
        }));
    };
    send(&mut tx);
    tx.publish(BASE).unwrap();
    // A window can still be drawing one frame when it already has the next.
    let drawing = rx.latest().unwrap().0.gles_frame().unwrap().clone();
    send(&mut tx);
    tx.publish(BASE).unwrap();
    let held = rx.latest().unwrap().0.gles_frame().unwrap();
    for _ in 0..100 {
        send(&mut tx);
        send(&mut tx);
        assert!(tx.publish(BASE).unwrap());
    }
    assert_eq!((drawing.texture.get(), held.texture.get()), (1, 2));
    let next = rx.latest().unwrap().0.gles_frame().unwrap();
    assert!(![1, 2].contains(&next.texture.get()));
}

#[cfg(feature = "gles")]
#[test]
fn shared_texture_survives_repeats_and_is_retired_by_software_video() {
    let (mut tx, mut rx) = frame_channel();
    let texture = Arc::new(std::num::NonZeroU32::new(7).unwrap());
    assert!(tx.submit_external(&GlesFrame {
        texture: texture.clone(),
        size: (1, 1),
        bottom_left: false,
        ready: None,
    }));
    assert!(tx.publish(BASE).unwrap());
    assert!(tx.repeat_frame());
    assert!(!tx.publish(BASE).unwrap());
    assert!(tx.snapshot().is_none());
    let (video, _) = rx.latest().unwrap();
    assert!(video.take_upload_if_needed(true).unwrap().is_none());
    assert!(Arc::ptr_eq(&video.gles_frame().unwrap().texture, &texture));
    submit(&mut tx, 42);
    assert!(tx.publish(BASE).unwrap());
    assert!(Arc::strong_count(&texture) > 1);
    receive(&mut rx, BASE, 42);
    assert!(rx.latest().unwrap().0.gles_frame().is_none());
    assert!(tx.publish(WIDE).unwrap());
    assert_eq!(Arc::strong_count(&texture), 1);
}

#[cfg(feature = "gles")]
#[test]
fn capture_pins_only_a_published_texture_and_its_final_geometry() {
    let (mut tx, mut rx) = frame_channel();
    let frame = GlesFrame {
        texture: Arc::new(std::num::NonZeroU32::new(7).unwrap()),
        size: (3, 5),
        bottom_left: true,
        ready: None,
    };
    assert!(tx.snapshot_gles().is_none());
    assert!(tx.submit_external(&frame));
    assert!(tx.publish(BASE).unwrap());
    assert!(tx.repeat_frame());
    assert!(tx.publish(WIDE).unwrap());
    assert_eq!(rx.latest().unwrap().1, WIDE);
    assert!(tx.set_rotation(1));
    assert_eq!(tx.rotation().turns(), 0);
    assert!(tx.publish(WIDE).unwrap());
    assert_eq!(tx.rotation().turns(), 1);
    let (rotated, _) = rx.latest().unwrap();
    assert_eq!(rotated.rotation(), tx.rotation());
    assert!(Arc::ptr_eq(
        &rotated.gles_frame().unwrap().texture,
        &frame.texture
    ));
    let (held, geometry) = tx.snapshot_gles().unwrap();
    assert_eq!(geometry, WIDE);
    assert_eq!(held.size, frame.size);
    assert!(held.bottom_left);
    assert!(Arc::ptr_eq(&held.texture, &frame.texture));

    assert!(tx.submit_external(&frame));
    assert!(tx.snapshot_gles().is_none());
    tx.invalidate();
    assert!(tx.snapshot_gles().is_none());
    drop((tx, rx));
    assert_eq!(Arc::strong_count(&frame.texture), 2);
    drop(held);
    assert_eq!(Arc::strong_count(&frame.texture), 1);
}

#[test]
fn invalidation_supersedes_even_unread_frames_without_resetting_counters() {
    let (mut tx, mut rx) = frame_channel();
    submit(&mut tx, 1);
    tx.publish_sampled(BASE, Instant::now()).unwrap();
    tx.invalidate();
    assert!(rx.latest().is_none());
    assert!(rx.timing().is_none());
    assert!(tx.snapshot().is_none());
    assert!(!tx.repeat_frame());
    assert!(!tx.publish(WIDE).unwrap());

    submit(&mut tx, 2);
    tx.publish_sampled(BASE, Instant::now()).unwrap();
    receive(&mut rx, BASE, 2);
    assert_eq!(tx.presentations(), 2);
    assert_eq!(rx.timing().unwrap().sequence, 2);
    assert!(tx.snapshot().is_some());
}

#[test]
fn coalesces_callbacks_and_preserves_consumed_state_across_repeats() {
    let (mut tx, mut rx) = frame_channel();
    assert!(tx.supports_repeat());
    assert!(!tx.repeat_frame());
    assert_eq!(tx.publish(BASE), Ok(false));
    assert!(rx.latest().is_none());

    submit(&mut tx, 1);
    submit(&mut tx, 2);
    assert!(tx.repeat_frame());
    assert!(rx.latest().is_none());
    assert_eq!(tx.publish(BASE), Ok(true));
    assert!(tx.repeat_frame());
    assert_eq!(tx.publish(BASE), Ok(false));
    receive(&mut rx, BASE, 2);
    assert!(tx.repeat_frame());
    assert_eq!(tx.publish(BASE), Ok(false));
    assert_eq!(tx.presentations(), 5);
    let (video, geometry) = rx.latest().unwrap();
    assert_eq!(geometry, BASE);
    assert_eq!(video.take_upload(), Ok(None));
}

#[test]
fn timing_follows_the_selected_image_not_the_newest_pending_image() {
    let (mut tx, mut rx) = frame_channel();
    let first = Instant::now();
    submit(&mut tx, 1);
    tx.publish_sampled(BASE, first).unwrap();
    receive(&mut rx, BASE, 1);
    assert!(tx.repeat_frame());
    assert!(!tx.publish_sampled(BASE, first).unwrap());
    submit(&mut tx, 2);
    tx.publish_sampled(BASE, first).unwrap();
    let last = Instant::now();
    tx.publish_sampled(WIDE, last).unwrap();
    assert_eq!(rx.timing().unwrap().sampled, first);
    assert_eq!(rx.timing().unwrap().sequence, 1);
    receive(&mut rx, WIDE, 2);
    let timing = rx.timing().unwrap();
    assert_eq!(timing.sampled, last);
    assert!(timing.published >= last);
    assert_eq!(timing.sequence, 3);
    tx.publish(BASE).unwrap();
    receive(&mut rx, BASE, 2);
    assert!(rx.timing().is_none());
}

#[test]
fn geometry_only_publications_share_pixels_even_when_the_image_was_skipped() {
    let (mut tx, mut rx) = frame_channel();
    submit(&mut tx, 1);
    assert_eq!(tx.publish(BASE), Ok(true));
    receive(&mut rx, BASE, 1);
    submit(&mut tx, 2);
    let pixels = tx.latest.pixels.bytes.as_ptr();
    assert_eq!(tx.publish(BASE), Ok(true));
    assert!(tx.repeat_frame());
    assert_eq!(tx.publish(WIDE), Ok(true));
    receive(&mut rx, WIDE, 2);
    assert_eq!(rx.latest().unwrap().0.pixels.bytes.as_ptr(), pixels);
    assert_eq!(tx.publish(BASE), Ok(true));
    receive(&mut rx, BASE, 2);
    assert_eq!(rx.latest().unwrap().0.pixels.bytes.as_ptr(), pixels);
    assert_eq!(tx.presentations(), 3);
}

#[test]
fn native_upload_uses_the_published_format_not_the_current_preference() {
    let (mut tx, mut rx) = frame_channel();
    let red = 0xf800u16.to_ne_bytes();
    let frame = VideoFrame {
        data: &red,
        width: 1,
        height: 1,
        pitch: 2,
        format: PixelFormat::Rgb565,
    };
    tx.submit_frame(frame);
    tx.publish(BASE).unwrap();
    rx.prefer_rgb565();
    assert_eq!(
        rx.latest().unwrap().0.take_image_if_needed(false),
        Ok(Some((1, 1, Image::Rgba(&[[255, 0, 0, 255]]))))
    );
    for _ in 0..4 {
        tx.submit_frame(frame);
        tx.publish(BASE).unwrap();
        assert_eq!(
            rx.latest().unwrap().0.take_image_if_needed(false),
            Ok(Some((1, 1, Image::Rgb565(&[red]))))
        );
        submit(&mut tx, 42);
        tx.publish(BASE).unwrap();
        assert_eq!(
            rx.latest().unwrap().0.take_image_if_needed(false),
            Ok(Some((1, 1, Image::Rgba(&[[0, 0, 42, 255]]))))
        );
    }
}

#[test]
fn native_upload_keeps_odd_rows_packed_across_redraws_and_snapshots() {
    let (mut tx, mut rx) = frame_channel();
    rx.prefer_rgb565();
    let red = 0xf800u16.to_ne_bytes();
    let blue = 0x001fu16.to_ne_bytes();
    tx.set_rotation(1);
    tx.submit_frame(VideoFrame {
        data: &[red[0], red[1], 99, blue[0], blue[1]],
        width: 1,
        height: 2,
        pitch: 3,
        format: PixelFormat::Rgb565,
    });
    tx.publish(BASE).unwrap();
    let (video, _) = rx.latest().unwrap();
    assert_eq!(video.rotation().turns(), 1);
    let packed = [red, blue];
    assert_eq!(
        video.take_image_if_needed(false),
        Ok(Some((1, 2, Image::Rgb565(&packed))))
    );
    assert!(video.pixels.expanded.as_ref().unwrap().get().is_none());
    assert!(tx.repeat_frame());
    assert!(!tx.publish(BASE).unwrap());
    assert_eq!(video.take_image_if_needed(false), Ok(None));
    let ((_, _, rgba), _) = tx.snapshot().unwrap();
    assert_eq!(rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
    assert_eq!(
        video.take_image_if_needed(true),
        Ok(Some((1, 2, Image::Rgb565(&packed))))
    );
    assert_eq!(video.take_upload(), Ok(None));
}

#[test]
fn packed_frames_keep_pitch_snapshot_and_upload_semantics_across_reuse() {
    let (mut tx, mut rx) = frame_channel();
    rx.prefer_rgb565();
    let geometry = Geometry { height: 2, ..BASE };
    for i in 0..12u16 {
        // Odd pitch and no final padding. Vary pixels to catch stale expansions.
        let [a, b] = i.to_ne_bytes();
        let [c, d] = 0xf800u16.to_ne_bytes();
        let now = Instant::now();
        tx.submit_frame(VideoFrame {
            data: &[a, b, 99, c, d],
            width: 1,
            height: 2,
            pitch: 3,
            format: PixelFormat::Rgb565,
        });
        assert!(tx.snapshot().is_none());
        tx.publish_sampled(geometry, now).unwrap();
        let (video, _, timing) = rx.latest_timed().unwrap();
        assert_eq!(timing.unwrap().sampled, now);
        let expected = [0, 0, (i * 33 / 4) as u8, 255, 255, 0, 0, 255];
        assert_eq!(tx.snapshot(), Some(((1, 2, expected.as_slice()), geometry)));
        assert_eq!(
            video.take_upload().unwrap(),
            Some((1, 2, expected.as_slice()))
        );
        assert_eq!(video.take_upload(), Ok(None));
    }
    submit(&mut tx, 77);
    tx.publish(BASE).unwrap();
    receive(&mut rx, BASE, 77);
}

#[test]
fn held_upload_does_not_block_publication_or_get_overwritten() {
    let (mut tx, mut rx) = frame_channel();
    submit(&mut tx, 0);
    tx.publish(BASE).unwrap();
    let (video, _) = rx.latest().unwrap();
    let (_, _, held) = video.take_upload().unwrap().unwrap();
    std::thread::spawn(move || {
        for blue in 1..=255 {
            submit(&mut tx, blue);
            assert_eq!(tx.publish(BASE), Ok(true));
            assert_eq!(tx.publish(WIDE), Ok(true));
        }
    })
    .join()
    .unwrap();
    assert_eq!(held, [0, 0, 0, 255]);
    receive(&mut rx, WIDE, 255);
}

#[test]
fn recycles_three_allocations_with_skips_and_geometry_changes() {
    let (mut tx, mut rx) = frame_channel();
    let mut storage = Vec::new();
    for blue in 0..=255 {
        submit(&mut tx, blue);
        let buffer = (
            Arc::as_ptr(&tx.latest.pixels),
            tx.latest.pixels.bytes.as_ptr(),
        );
        if blue < 3 {
            assert!(!storage.contains(&buffer));
            storage.push(buffer);
        } else {
            assert!(storage.contains(&buffer));
        }
        tx.publish(BASE).unwrap();
        if blue % 2 == 0 {
            tx.publish(WIDE).unwrap();
            receive(&mut rx, WIDE, blue);
        }
    }
}

#[test]
fn sticky_conversion_error_never_replaces_last_good_publication() {
    let (mut tx, mut rx) = frame_channel();
    submit(&mut tx, 1);
    tx.publish(BASE).unwrap();
    submit(&mut tx, 2);
    tx.submit_frame(VideoFrame {
        data: &[],
        width: 0,
        height: 1,
        pitch: 0,
        format: PixelFormat::Rgb565,
    });
    assert_eq!(tx.publish(WIDE), Err("empty video frame"));
    assert!(!tx.repeat_frame());
    submit(&mut tx, 3);
    assert_eq!(tx.publish(BASE), Err("empty video frame"));
    assert_eq!(tx.presentations(), 4);
    receive(&mut rx, BASE, 1);
}

#[test]
fn consumer_conversion_cannot_modify_the_publishers_last_image() {
    let (mut tx, mut rx) = frame_channel();
    submit(&mut tx, 42);
    tx.publish(BASE).unwrap();
    let (video, _) = rx.latest().unwrap();
    submit(video, 255);
    receive(&mut rx, BASE, 255);
    tx.publish(WIDE).unwrap();
    receive(&mut rx, WIDE, 42);
}

#[test]
#[ignore = "throughput measurement; run in release mode with --ignored --nocapture"]
fn benchmark_frame_channel() {
    use std::{hint::black_box, time::Instant};

    let (mut tx, mut rx) = frame_channel();
    let geometry = Geometry {
        width: 320,
        height: 240,
        aspect_ratio: None,
    };
    let pixels = vec![0x55; 320 * 240 * 4];
    let frame = VideoFrame {
        data: &pixels,
        width: geometry.width,
        height: geometry.height,
        pitch: 320 * 4,
        format: PixelFormat::Xrgb8888,
    };
    let mut step = || {
        tx.submit_frame(black_box(frame));
        tx.publish(geometry).unwrap();
        let (video, _) = rx.latest().unwrap();
        black_box(video.take_upload().unwrap().unwrap());
    };
    for _ in 0..3 {
        step();
    }
    let start = Instant::now();
    let steps = 3600;
    for _ in 0..steps {
        step();
    }
    let elapsed = start.elapsed().as_secs_f64();
    println!(
        "320x240 XRGB8888 conversion and handoff: {:.1} µs/frame",
        elapsed * 1e6 / f64::from(steps)
    );
}
