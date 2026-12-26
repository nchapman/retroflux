use super::Order;
use std::hint::black_box;
use std::time::Instant;

// The previous host readback: copy first, then convert in place.
fn two_pass(order: Order, mapped: &[u8], pixels: &mut [u8]) {
    pixels.copy_from_slice(mapped);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if matches!(order, Order::Rgba) {
            pixel.swap(0, 2);
        }
        pixel[3] = 0xff;
        #[cfg(target_endian = "big")]
        pixel.reverse();
    }
}

fn frame(count: usize) -> Vec<u8> {
    (0..count as u32)
        .flat_map(|i| i.wrapping_mul(0x9e37_79b9).to_le_bytes())
        .collect()
}

#[test]
fn fused_copy_matches_two_pass_for_unaligned_frames_and_tails() {
    let input = frame(1025);
    for order in [Order::Rgba, Order::Bgra] {
        for count in (0..=65).chain([255, 256, 257, 1023, 1024]) {
            let mapped = &input[1..1 + count * 4];
            let mut expected = vec![0x55; mapped.len()];
            let mut actual = vec![0xaa; mapped.len() + 2];
            two_pass(order, mapped, &mut expected);
            order.copy_xrgb(mapped, &mut actual[1..1 + mapped.len()]);
            assert_eq!(actual[1..1 + mapped.len()], expected);
            assert_eq!([actual[0], actual[mapped.len() + 1]], [0xaa; 2]);
        }
    }
}

#[test]
#[ignore = "CPU-only paired readback benchmark; run in release with --ignored --nocapture"]
fn bench_copy_xrgb() {
    for scale in [1, 4, 8] {
        let count = 320 * 240 * scale * scale;
        let mapped = frame(count);
        let mut pixels = vec![0; mapped.len()];
        let iterations = 512 / (scale * scale);
        for (name, order) in [("RGBA", Order::Rgba), ("BGRA", Order::Bgra)] {
            let mut expected = vec![0; mapped.len()];
            two_pass(order, &mapped, &mut expected);
            pixels.fill(0xaa);
            order.copy_xrgb(&mapped, &mut pixels);
            assert_eq!(pixels, expected);
            let mut measure = |copy: fn(Order, &[u8], &mut [u8])| {
                let start = Instant::now();
                for _ in 0..iterations {
                    copy(black_box(order), black_box(&mapped), black_box(&mut pixels));
                    black_box(&pixels);
                }
                start.elapsed().as_secs_f64() * 1e6 / iterations as f64
            };
            let mut old = [0.0; 11];
            let mut new = [0.0; 11];
            for i in 0..old.len() {
                if i % 2 == 0 {
                    old[i] = measure(two_pass);
                    new[i] = measure(Order::copy_xrgb);
                } else {
                    new[i] = measure(Order::copy_xrgb);
                    old[i] = measure(two_pass);
                }
            }
            old.sort_by(f64::total_cmp);
            new.sort_by(f64::total_cmp);
            println!(
                "{name} {scale}x median us/frame: two-pass {:.3}, fused {:.3}, {:.2}x",
                old[5],
                new[5],
                old[5] / new[5]
            );
        }
    }
}
