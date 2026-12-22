use retroflux_dsp::{StereoQueue, floor_pcm, round_shift, wrapping_round_shift};

#[test]
fn floor_before_saturating_at_every_q15_boundary() {
    for integer in -65536_i64..65536 {
        for fraction in [0, 1, 16383, 16384, 32767] {
            let fixed = (integer * 32768 + fraction) as i32;
            assert_eq!(floor_pcm::<15>(fixed), integer.clamp(-32768, 32767) as i16);
        }
    }
    assert_eq!(floor_pcm::<0>(i32::MAX), i16::MAX);
    assert_eq!(floor_pcm::<31>(i32::MIN), -1);
}

#[test]
fn rounding_matches_wide_biased_division() {
    fn check<const F: u32>() {
        let width = 1_i128 << F;
        for base in [i64::MIN, -65536, -1, 0, 1, 65536, i64::MAX] {
            for offset in [-1, 0, 1, width / 2 - 1, width / 2, width / 2 + 1] {
                let value = (i128::from(base) + offset) as i64;
                let expected = (i128::from(value) + width / 2).div_euclid(width);
                assert_eq!(i128::from(round_shift::<F>(value)), expected);
                let biased = (i128::from(value) + width / 2) as i64;
                assert_eq!(
                    i128::from(wrapping_round_shift::<F>(value)),
                    i128::from(biased).div_euclid(width)
                );
            }
        }
    }
    check::<1>();
    check::<15>();
    check::<16>();
    check::<63>();
}

#[test]
fn unwinding_a_writer_does_not_replay_submitted_audio() {
    let mut queue = StereoQueue::<1>::default();
    queue.push_latest([1, 2]);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        queue.drain_batch(|_| panic!("writer failed"));
    }));
    assert!(result.is_err());
    assert!(queue.is_empty());
    assert!(queue.try_push([3, 4]));
}

#[test]
fn wrapped_batch_is_submitted_once_even_on_failure() {
    let mut queue = StereoQueue::<3>::default();
    for i in 0..5 {
        queue.push_latest([i, -i]);
    }
    let result = queue.drain_batch(|pairs| {
        assert_eq!(pairs, [[2, -2], [3, -3], [4, -4]]);
        Err::<(), _>("short write")
    });
    assert_eq!(result, Err("short write"));
    assert_eq!(queue.drain_batch(<[_]>::len), 0);
}

#[test]
fn overflow_wrap_and_partial_drain_keep_stereo_order() {
    let mut queue = StereoQueue::<3>::default();
    for i in 1..=3 {
        assert!(queue.try_push([i, -i]));
    }
    assert!(!queue.try_push([4, -4]));
    assert_eq!(queue.iter().next(), Some(&[1, -1]));
    queue.push_latest([4, -4]);
    let (head, tail) = queue.as_slices();
    assert!(
        head.iter()
            .chain(tail)
            .copied()
            .eq([[2, -2], [3, -3], [4, -4]])
    );
    assert_eq!(queue.drain(2).next(), Some([2, -2]));
    assert_eq!(queue.len(), 1);
    let mut restored = StereoQueue::<3>::default();
    for &pair in queue.iter() {
        assert!(restored.try_push(pair));
    }
    assert_eq!(restored, queue.clone());
    queue.clear();
    assert!(queue.is_empty());
    assert!(restored.drain(usize::MAX).eq([[4, -4]]));
    assert!(restored.drain(0).next().is_none());
}
