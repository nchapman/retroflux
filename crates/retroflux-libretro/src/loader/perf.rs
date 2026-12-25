//! Stateless callbacks: cores may read the clock from worker threads. Neither
//! the counter nor its identifier is retained past the synchronous call.

use std::sync::LazyLock;
use std::time::Instant;

use retroflux_libretro_sys::*;

pub(super) const INTERFACE: retro_perf_callback = retro_perf_callback {
    get_time_usec: Some(micros),
    get_cpu_features: Some(features),
    get_perf_counter: Some(ticks),
    perf_register: Some(register),
    perf_start: Some(start),
    perf_stop: Some(stop),
    perf_log: Some(log),
};

extern "C" fn ticks() -> u64 {
    static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
    EPOCH.elapsed().as_nanos() as u64
}

extern "C" fn micros() -> i64 {
    (ticks() / 1000) as i64
}

extern "C" fn features() -> u64 {
    static MASK: LazyLock<u32> = LazyLock::new(detect);
    u64::from(*MASK)
}

#[cfg(target_arch = "aarch64")]
fn detect() -> u32 {
    use std::arch::is_aarch64_feature_detected as has;
    let mut mask = 0;
    if has!("neon") {
        mask |= RETRO_SIMD_NEON | RETRO_SIMD_ASIMD;
    }
    if has!("crc") {
        mask |= RETRO_SIMD_CRC32;
    }
    if has!("aes") {
        mask |= RETRO_SIMD_AES;
    }
    mask
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn detect() -> u32 {
    use std::is_x86_feature_detected as has;
    let flags = [
        (cfg!(target_arch = "x86_64"), RETRO_SIMD_CMOV),
        (has!("mmx"), RETRO_SIMD_MMX),
        (has!("sse"), RETRO_SIMD_SSE | RETRO_SIMD_MMXEXT),
        (has!("sse2"), RETRO_SIMD_SSE2),
        (has!("sse3"), RETRO_SIMD_SSE3),
        (has!("ssse3"), RETRO_SIMD_SSSE3),
        (has!("sse4.1"), RETRO_SIMD_SSE4),
        (has!("sse4.2"), RETRO_SIMD_SSE42),
        (has!("avx"), RETRO_SIMD_AVX),
        (has!("avx2"), RETRO_SIMD_AVX2),
        (has!("fma"), RETRO_SIMD_FMA3),
        (has!("aes"), RETRO_SIMD_AES),
        (has!("pclmulqdq"), RETRO_SIMD_PCLMUL),
        (has!("popcnt"), RETRO_SIMD_POPCNT),
        (has!("movbe"), RETRO_SIMD_MOVBE),
        (has!("lzcnt"), RETRO_SIMD_LZCNT),
    ];
    flags
        .into_iter()
        .filter(|(yes, _)| *yes)
        .fold(0, |mask, (_, bit)| mask | bit)
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
fn detect() -> u32 {
    0
}

unsafe extern "C" fn register(ptr: *mut retro_perf_counter) {
    // SAFETY: The core supplies exclusive, initialized counter storage.
    if let Some(counter) = unsafe { ptr.as_mut() }.filter(|c| !c.registered) {
        counter.registered = !counter.ident.is_null();
    }
}

unsafe extern "C" fn start(ptr: *mut retro_perf_counter) {
    // SAFETY: The core lends its registered counter for this call only.
    if let Some(counter) = unsafe { ptr.as_mut() }.filter(|c| c.registered) {
        counter.call_cnt = counter.call_cnt.wrapping_add(1);
        counter.start = ticks();
    }
}

unsafe extern "C" fn stop(ptr: *mut retro_perf_counter) {
    // SAFETY: Same exclusive access as start. Unsigned ticks may wrap.
    if let Some(counter) = unsafe { ptr.as_mut() }.filter(|c| c.registered) {
        counter.total = counter
            .total
            .wrapping_add(ticks().wrapping_sub(counter.start));
    }
}

// Like RetroArch with performance logging disabled, leave results in the
// core's counters without printing them or keeping a registry of pointers.
extern "C" fn log() {}

#[test]
fn duplicate_registration_never_revalidates_or_revokes_a_counter() {
    let mut counter = retro_perf_counter {
        ident: std::ptr::null(),
        registered: false,
        start: 0,
        call_cnt: 0,
        total: 0,
    };
    // SAFETY: Exclusive initialized storage; the callback checks for a missing
    // identifier but never dereferences it, even on a malformed repeat request.
    unsafe {
        register(&mut counter);
        assert!(!counter.registered);
        counter.ident = c"frame".as_ptr();
        register(&mut counter);
        assert!(counter.registered);
        counter.ident = std::ptr::null();
        register(&mut counter);
        assert!(counter.registered);
    }
}
