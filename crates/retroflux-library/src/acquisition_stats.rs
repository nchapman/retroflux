//! Process-wide counters for a single disposable acquisition benchmark.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

#[cfg(feature = "sqlite-catalog")]
mod wal {
    use super::*;
    use rusqlite::{Connection, hooks::Wal};

    static COMMITS: AtomicU64 = AtomicU64::new(0);
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    static CHECKPOINTS: AtomicU64 = AtomicU64::new(0);

    // Single connection, no competing readers. Installing the hook replaces
    // SQLite's auto-checkpoint, so preserve its configured passive threshold.
    pub(crate) fn trace_wal(db: &mut Connection) -> rusqlite::Result<()> {
        let limit: i32 = db.query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0))?;
        let mut previous = 0;
        db.wal_hook(Some(move |wal: &mut Wal, pages: i32| {
            COMMITS.fetch_add(1, Relaxed);
            FRAMES.fetch_add((pages - previous) as u64, Relaxed);
            previous = pages;
            if limit > 0 && pages >= limit {
                wal.checkpoint()?;
                CHECKPOINTS.fetch_add(1, Relaxed);
                previous = 0;
            }
            Ok(())
        }))
    }

    /// WAL commits, frames and automatic checkpoints (excludes close).
    pub fn wal_writes() -> (u64, u64, u64) {
        (
            COMMITS.load(Relaxed),
            FRAMES.load(Relaxed),
            CHECKPOINTS.load(Relaxed),
        )
    }
}

#[cfg(feature = "sqlite-catalog")]
pub(crate) use wal::trace_wal;
#[cfg(feature = "sqlite-catalog")]
pub use wal::wal_writes;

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
