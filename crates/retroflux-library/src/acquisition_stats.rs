//! Process-wide counters for a single disposable acquisition benchmark.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

static SCANS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static WAIT: AtomicU64 = AtomicU64::new(0);

static STAGE_WRITES: AtomicU64 = AtomicU64::new(0);
static STAGE_BYTES: AtomicU64 = AtomicU64::new(0);
static DIGEST_BYTES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn staged(bytes: usize) {
    STAGE_WRITES.fetch_add(1, Relaxed);
    STAGE_BYTES.fetch_add(bytes as u64, Relaxed);
}

pub(crate) fn digested(bytes: u64) {
    DIGEST_BYTES.fetch_add(bytes, Relaxed);
}

/// Gamelist output calls, bytes staged, and bytes hashed for coarse file stamps.
pub fn storage() -> (u64, u64, u64) {
    (
        STAGE_WRITES.load(Relaxed),
        STAGE_BYTES.load(Relaxed),
        DIGEST_BYTES.load(Relaxed),
    )
}

pub(crate) fn scan(bytes: u64) {
    SCANS.fetch_add(1, Relaxed);
    BYTES.fetch_add(bytes, Relaxed);
}

pub(crate) fn replaced() {
    WRITES.fetch_add(1, Relaxed);
}

pub(crate) fn waited(elapsed: Duration) {
    WAIT.fetch_max(elapsed.as_nanos() as u64, Relaxed);
}

pub fn snapshot() -> (u64, u64, u64, Duration) {
    (
        SCANS.load(Relaxed),
        BYTES.load(Relaxed),
        WRITES.load(Relaxed),
        Duration::from_nanos(WAIT.load(Relaxed)),
    )
}
