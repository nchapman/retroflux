//! Keep this in its own binary so both requests start with a cold cache.
#![cfg(unix)]

#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::{fs, os::unix::fs::MetadataExt, sync::Barrier, thread};

#[test]
fn parallel_requests_keep_the_published_library_in_place() {
    let start = Barrier::new(2);
    let open = || {
        start.wait();
        let path = support::build_core("retroflux-pulse-libretro");
        fs::File::open(path).unwrap()
    };
    let (a, b) = thread::scope(|scope| {
        let other = scope.spawn(open);
        (open(), other.join().unwrap())
    });
    // Keep the files open: an unlinked inode cannot be recycled under us.
    let path = support::build_core("retroflux-pulse-libretro");
    let published = fs::metadata(path).unwrap().ino();
    for file in [a, b] {
        assert_eq!(file.metadata().unwrap().ino(), published);
    }
}
