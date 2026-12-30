//! Keep the allocator measurement in its own single-test process.
use retroflux_dsp::StereoQueue;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;

#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn retaining_a_wrapped_prefix_and_refilling_never_allocates() {
    let mut queue = StereoQueue::<8>::default();
    for i in 0..12 {
        queue.push_latest([i, -i]);
    }
    // A partially consumed drain still removes the entire selected prefix.
    assert_eq!(queue.drain(2).next(), Some([4, -4]));
    assert!(!queue.as_slices().1.is_empty());

    let region = Region::new(ALLOC);
    queue.truncate(4);
    for i in 12..16 {
        assert!(queue.try_push([i, -i]));
    }
    assert!(!queue.try_push([16, -16]));
    queue.push_latest([16, -16]);
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );
    let expected = [7, 8, 9, 12, 13, 14, 15, 16].map(|i| [i, -i]);
    assert!(queue.drain(usize::MAX).eq(expected));
}
