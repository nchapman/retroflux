//! This test owns the process's single core slot. Keep other in-process
//! loader scenarios in separate integration test binaries.

mod fixtures;

use fixtures::fixture;

#[test]
fn dropping_the_handle_does_not_allow_in_process_replacement() {
    use retroflux_libretro::{CoreError, LibretroCore};

    let path = fixture("LIFETIME");
    // SAFETY: This test builds the fixture from our C source against the pinned header.
    #[allow(unsafe_code)]
    let open = || unsafe { LibretroCore::open(&path) };
    let snapshot = {
        let core = open().unwrap();
        assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
        let first = core.system_info().unwrap();
        assert_eq!(core.system_info().unwrap(), first);
        first
    };
    assert_eq!(snapshot.name, "Fixture");
    assert!(matches!(open(), Err(CoreError::AlreadyLoaded)));
}
