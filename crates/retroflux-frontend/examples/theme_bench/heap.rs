//! Process-wide Rust heap deltas, including any concurrent workers. Net requested
//! bytes are not RSS: native allocations, fragmentation and allocator caches are out.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};

#[global_allocator]
static HEAP: Heap = Heap;
struct Heap;

static ENABLED: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static NET: AtomicIsize = AtomicIsize::new(0);

// Only enable counter writes for the forced unchanged loops, not navigation.
pub fn measure(run: impl FnOnce()) -> (usize, isize) {
    CALLS.store(0, Relaxed);
    NET.store(0, Relaxed);
    ENABLED.store(true, Relaxed);
    run();
    ENABLED.store(false, Relaxed);
    (CALLS.load(Relaxed), NET.load(Relaxed))
}

fn record(ptr: *mut u8, old: usize, new: usize) -> *mut u8 {
    if ENABLED.load(Relaxed) && !ptr.is_null() {
        CALLS.fetch_add(1, Relaxed);
        NET.fetch_add(new as isize - old as isize, Relaxed);
    }
    ptr
}

#[allow(unsafe_code)]
// SAFETY: Forward every operation unchanged to System. Accounting uses only
// non-allocating atomics and never reads or modifies the allocated memory.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: Same layout and preconditions as the caller.
        record(unsafe { System.alloc(layout) }, 0, layout.size())
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: Same layout and preconditions as the caller.
        record(unsafe { System.alloc_zeroed(layout) }, 0, layout.size())
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: All blocks came from System; forward the original arguments.
        let resized = unsafe { System.realloc(ptr, layout, size) };
        record(resized, layout.size(), size)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ENABLED.load(Relaxed) {
            NET.fetch_sub(layout.size() as isize, Relaxed);
        }
        // SAFETY: All blocks came from System; forward the original arguments.
        unsafe { System.dealloc(ptr, layout) }
    }
}
