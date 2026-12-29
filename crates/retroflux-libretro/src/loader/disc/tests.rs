use std::cell::RefCell;
use std::ptr;

use super::*;
use crate::Directories;
use crate::loader::callbacks;

#[derive(Debug, PartialEq)]
enum Action {
    Tray(bool),
    Insert(u32),
}

#[derive(Default)]
struct Drive {
    open: bool,
    current: u32,
    images: u32,
    refuse: Option<Action>,
    misdirect: Option<u32>,
    on_count: Option<u32>,
    can_dupe: Option<bool>,
    on_label: Option<u32>,
    response: Option<(&'static [u8], bool)>,
    queries: Vec<u32>,
    initial: Option<(u32, String)>,
    actions: Vec<Action>,
}

thread_local! {
    static DRIVE: RefCell<Drive> = RefCell::default();
}

extern "C" fn tray(open: bool) -> bool {
    DRIVE.with_borrow_mut(|d| {
        d.actions.push(Action::Tray(open));
        if d.refuse == Some(Action::Tray(open)) {
            return false;
        }
        d.open = open;
        true
    })
}

extern "C" fn ejected() -> bool {
    DRIVE.with_borrow(|d| d.open)
}

extern "C" fn insert(index: u32) -> bool {
    DRIVE.with_borrow_mut(|d| {
        d.actions.push(Action::Insert(index));
        if !d.open {
            return false;
        }
        // Simulate a partial change on failure.
        d.current = if d.misdirect == Some(index) { 2 } else { index };
        d.refuse != Some(Action::Insert(index))
    })
}

extern "C" fn current() -> u32 {
    DRIVE.with_borrow(|d| d.current)
}

extern "C" fn count() -> u32 {
    if let Some(cmd) = DRIVE.with_borrow(|d| d.on_count) {
        if cmd == RETRO_ENVIRONMENT_GET_CAN_DUPE {
            DRIVE.with_borrow_mut(|d| d.can_dupe = query_dupe());
            return DRIVE.with_borrow(|d| d.images);
        }
        // SAFETY: The fixture only requests shutdown or deregistration.
        unsafe { callbacks::environment(cmd, ptr::null_mut()) };
    }
    DRIVE.with_borrow(|d| d.images)
}

const LEGACY: u32 = RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE;
const EXT: u32 = RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE;

unsafe extern "C" fn label(index: u32, out: *mut std::ffi::c_char, len: usize) -> bool {
    let (cmd, response) = DRIVE.with_borrow_mut(|d| {
        d.queries.push(index);
        (d.on_label, d.response)
    });
    if let Some(cmd) = cmd {
        // SAFETY: The fixture only requests shutdown or deregistration.
        unsafe { callbacks::environment(cmd, ptr::null_mut()) };
    }
    let (bytes, success) = response.unwrap_or((b"Bonus\0ignored", true));
    // SAFETY: The caller provides len writable bytes disjoint from the fixture.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), bytes.len().min(len)) };
    success
}

unsafe extern "C" fn path(index: u32, out: *mut std::ffi::c_char, len: usize) -> bool {
    let bytes = b"../disc.cue\0";
    if index != 2 || len < bytes.len() {
        return false;
    }
    // SAFETY: The caller provides len writable bytes disjoint from the fixture.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), bytes.len()) };
    true
}

unsafe extern "C" fn initial(index: u32, path: *const std::ffi::c_char) -> bool {
    // SAFETY: The host passes a C string that lives through this call.
    let path = unsafe { CStr::from_ptr(path) }.to_str().unwrap().to_owned();
    DRIVE.with_borrow_mut(|d| d.initial = Some((index, path)));
    false
}

fn register(cmd: u32) -> Environment {
    register_with(cmd, None, None)
}

fn register_with(
    cmd: u32,
    get_image_label: retro_get_image_label_t,
    get_image_path: retro_get_image_path_t,
) -> Environment {
    DRIVE.replace(Drive {
        images: 3,
        ..Drive::default()
    });
    let mut env = Environment::new(
        Directories {
            system: ".".into(),
            save: ".".into(),
        },
        Default::default(),
    )
    .unwrap();
    let mut legacy = retro_disk_control_callback {
        set_eject_state: Some(tray),
        get_eject_state: Some(ejected),
        get_image_index: Some(current),
        set_image_index: Some(insert),
        get_num_images: Some(count),
        replace_image_index: None,
        add_image_index: None,
    };
    let mut ext = retro_disk_control_ext_callback {
        set_eject_state: legacy.set_eject_state,
        get_eject_state: legacy.get_eject_state,
        get_image_index: legacy.get_image_index,
        set_image_index: legacy.set_image_index,
        get_num_images: legacy.get_num_images,
        replace_image_index: None,
        add_image_index: None,
        set_initial_image: Some(initial),
        get_image_path,
        get_image_label,
    };
    let data = match cmd {
        LEGACY => (&raw mut legacy).cast(),
        EXT => (&raw mut ext).cast(),
        _ => unreachable!(),
    };
    // SAFETY: The matching table lives through registration only.
    assert!(unsafe { env.command(None, false, cmd, data) });
    env
}

fn actions() -> Vec<Action> {
    DRIVE.with_borrow_mut(|d| std::mem::take(&mut d.actions))
}

#[test]
fn both_interfaces_copy_hooks_and_switch_existing_images_only() {
    use Action::*;
    for cmd in [LEGACY, EXT] {
        let mut env = register(cmd);
        let mut version = 0_u32;
        // SAFETY: The version command writes one unsigned integer.
        assert!(unsafe {
            env.command(
                None,
                false,
                RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION,
                (&raw mut version).cast(),
            )
        });
        assert_eq!(version, 1);
        assert_eq!(
            status(&mut env).unwrap(),
            Some(DiscStatus {
                current: Some(0),
                count: 3
            })
        );
        change(&mut env, 0).unwrap();
        assert!(change(&mut env, 3).is_err());
        assert!(actions().is_empty());
        change(&mut env, 2).unwrap();
        assert_eq!(actions(), [Tray(true), Insert(2), Tray(false)]);
        assert_eq!(
            status(&mut env).unwrap(),
            Some(DiscStatus {
                current: Some(2),
                count: 3
            })
        );
        DRIVE.with_borrow_mut(|d| {
            d.open = true;
            d.current = u32::MAX;
        });
        assert_eq!(
            status(&mut env).unwrap(),
            Some(DiscStatus {
                current: None,
                count: 3
            })
        );
        change(&mut env, 1).unwrap();
        assert_eq!(actions(), [Insert(1), Tray(false)]);
        // SAFETY: Null deregisters the interface.
        assert!(unsafe { env.command(None, false, cmd, ptr::null_mut()) });
        assert_eq!(status(&mut env).unwrap(), None);
        assert!(change(&mut env, 2).is_err());
        assert!(actions().is_empty());
    }
}

#[test]
fn the_initial_disc_is_offered_only_to_cores_that_support_it() {
    let offered = |env: &mut Environment| {
        // The fixture refuses, which must not prevent the game from loading.
        set_initial(env, 1, c"/roms/Disc 2.chd").unwrap();
        DRIVE.with_borrow_mut(|d| d.initial.take())
    };
    let mut env = register(EXT);
    let expected = (1, "/roms/Disc 2.chd".to_owned());
    assert_eq!(offered(&mut env), Some(expected));
    assert_eq!(offered(&mut register(LEGACY)), None);
    env.discs = None;
    assert_eq!(offered(&mut env), None);
    assert!(actions().is_empty());
}

#[test]
fn disc_status_keeps_images_available_without_a_mounted_disc() {
    let mut env = register(EXT);
    for index in [3, u32::MAX] {
        DRIVE.with_borrow_mut(|d| d.current = index);
        assert_eq!(
            status(&mut env).unwrap(),
            Some(DiscStatus {
                current: None,
                count: 3
            })
        );
        assert!(actions().is_empty());
        change(&mut env, 0).unwrap();
        assert_eq!(
            actions(),
            [Action::Tray(true), Action::Insert(0), Action::Tray(false)]
        );
    }
}

#[test]
fn disc_status_treats_deregistration_during_query_as_unavailable() {
    let mut env = register(EXT);
    DRIVE.with_borrow_mut(|d| d.on_count = Some(LEGACY));
    assert_eq!(status(&mut env).unwrap(), None);
    assert!(actions().is_empty());
}

#[test]
fn disc_status_propagates_shutdown_and_callback_failures() {
    let mut env = register(EXT);
    DRIVE.with_borrow_mut(|d| d.on_count = Some(RETRO_ENVIRONMENT_SHUTDOWN));
    assert!(matches!(status(&mut env), Err(CoreError::Shutdown)));
    let mut outer = register(LEGACY);
    let mut inner = register(EXT);
    let result = invoke(&mut outer, None, false, || status(&mut inner)).unwrap();
    assert!(matches!(result, Err(CoreError::Callback(_))));
    assert!(actions().is_empty());
}

#[test]
fn empty_and_single_image_drives_need_no_tray_operations() {
    let mut env = register(LEGACY);
    DRIVE.with_borrow_mut(|d| d.images = 0);
    assert_eq!(status(&mut env).unwrap(), None);
    assert!(change(&mut env, 0).is_err());
    DRIVE.with_borrow_mut(|d| d.images = 1);
    assert_eq!(
        status(&mut env).unwrap(),
        Some(DiscStatus {
            current: Some(0),
            count: 1
        })
    );
    change(&mut env, 0).unwrap();
    assert!(change(&mut env, 1).is_err());
    assert!(actions().is_empty());
}

#[test]
fn incomplete_registration_disables_previous_hooks() {
    let mut env = register(EXT);
    let mut incomplete = retro_disk_control_callback {
        set_eject_state: Some(tray),
        get_eject_state: Some(ejected),
        get_image_index: Some(current),
        set_image_index: None,
        get_num_images: Some(count),
        replace_image_index: None,
        add_image_index: None,
    };
    // SAFETY: The command receives the corresponding live table.
    assert!(unsafe { env.command(None, false, LEGACY, (&raw mut incomplete).cast()) });
    assert_eq!(status(&mut env).unwrap(), None);
    assert!(change(&mut env, 1).is_err());
    assert!(actions().is_empty());
}

#[test]
fn a_misdirected_selection_restores_the_previous_index_before_closing() {
    use Action::*;
    for cmd in [LEGACY, EXT] {
        let mut env = register(cmd);
        DRIVE.with_borrow_mut(|d| d.misdirect = Some(1));
        assert!(change(&mut env, 1).is_err());
        assert_eq!(actions(), [Tray(true), Insert(1), Insert(0), Tray(false)]);
        assert_eq!(status(&mut env).unwrap().unwrap().current, Some(0));
    }
}

#[test]
fn tray_refusals_allow_recovery_without_reopening_the_drive() {
    use Action::*;
    let mut env = register(EXT);
    DRIVE.with_borrow_mut(|d| d.refuse = Some(Tray(true)));
    assert!(change(&mut env, 1).is_err());
    assert_eq!(actions(), [Tray(true)]);
    DRIVE.with_borrow_mut(|d| d.refuse = Some(Insert(1)));
    assert!(change(&mut env, 1).is_err());
    assert_eq!(actions(), [Tray(true), Insert(1), Insert(0), Tray(false)]);
    assert_eq!(
        status(&mut env).unwrap(),
        Some(DiscStatus {
            current: Some(0),
            count: 3
        })
    );
    DRIVE.with_borrow_mut(|d| d.refuse = Some(Tray(false)));
    assert!(change(&mut env, 1).is_err());
    assert_eq!(actions(), [Tray(true), Insert(1), Tray(false)]);
    assert_eq!(
        status(&mut env).unwrap(),
        Some(DiscStatus {
            current: None,
            count: 3
        })
    );
    DRIVE.with_borrow_mut(|d| d.refuse = None);
    change(&mut env, 1).unwrap();
    assert_eq!(actions(), [Tray(false)]);
    assert_eq!(
        status(&mut env).unwrap(),
        Some(DiscStatus {
            current: Some(1),
            count: 3
        })
    );
}

#[test]
fn nested_shutdown_or_deregistration_stops_before_eject() {
    for cmd in [RETRO_ENVIRONMENT_SHUTDOWN, LEGACY] {
        let mut env = register(EXT);
        DRIVE.with_borrow_mut(|d| d.on_count = Some(cmd));
        let error = change(&mut env, 2).unwrap_err();
        assert_eq!(
            matches!(error, CoreError::Shutdown),
            cmd == RETRO_ENVIRONMENT_SHUTDOWN
        );
        assert!(actions().is_empty());
    }
}

#[test]
fn image_text_is_optional_per_hook_and_never_changes_the_drive() {
    for cmd in [LEGACY, EXT] {
        let mut env = register(cmd);
        assert_eq!(image_text(&mut env, 0, ImageText::Label).unwrap(), None);
        assert_eq!(image_text(&mut env, 0, ImageText::Path).unwrap(), None);
    }
    let mut env = register_with(EXT, Some(label), None);
    DRIVE.with_borrow_mut(|d| d.open = true);
    assert_eq!(
        image_text(&mut env, 1, ImageText::Label)
            .unwrap()
            .as_deref(),
        Some("Bonus")
    );
    assert_eq!(image_text(&mut env, 1, ImageText::Path).unwrap(), None);
    for index in [3, u32::MAX] {
        assert_eq!(image_text(&mut env, index, ImageText::Label).unwrap(), None);
    }
    DRIVE.with_borrow_mut(|d| d.images = 0);
    assert_eq!(image_text(&mut env, 0, ImageText::Label).unwrap(), None);
    DRIVE.with_borrow(|d| assert_eq!(d.queries, [1]));
    assert!(actions().is_empty());

    let mut env = register_with(EXT, None, Some(path));
    assert_eq!(
        image_text(&mut env, 2, ImageText::Path).unwrap().as_deref(),
        Some("../disc.cue")
    );
    assert_eq!(image_text(&mut env, 2, ImageText::Label).unwrap(), None);
    assert!(actions().is_empty());
}

#[test]
fn image_text_requires_success_and_nonempty_terminated_utf8() {
    let mut env = register_with(EXT, Some(label), None);
    for response in [
        (&b"ignored\0"[..], false),
        (b"\0", true),
        (b"unterminated", true),
        (b"\xff\0", true),
        (&[b'x'; 4096], true),
    ] {
        DRIVE.with_borrow_mut(|d| d.response = Some(response));
        assert_eq!(image_text(&mut env, 0, ImageText::Label).unwrap(), None);
    }
}

#[test]
fn image_text_checks_registration_and_routes_each_callback() {
    let mut env = register_with(EXT, Some(label), None);
    DRIVE.with_borrow_mut(|d| d.on_count = Some(LEGACY));
    assert_eq!(image_text(&mut env, 0, ImageText::Label).unwrap(), None);
    DRIVE.with_borrow(|d| assert!(d.queries.is_empty()));

    let mut env = register_with(EXT, Some(label), None);
    DRIVE.with_borrow_mut(|d| d.on_label = Some(EXT));
    assert_eq!(image_text(&mut env, 0, ImageText::Label).unwrap(), None);
    assert!(env.discs.is_none());

    let mut env = register_with(EXT, Some(label), None);
    DRIVE.with_borrow_mut(|d| d.on_label = Some(RETRO_ENVIRONMENT_SHUTDOWN));
    assert!(matches!(
        image_text(&mut env, 0, ImageText::Label),
        Err(CoreError::Shutdown)
    ));

    let mut outer = register(LEGACY);
    let mut inner = register_with(EXT, Some(label), None);
    let result = invoke(&mut outer, None, false, || {
        image_text(&mut inner, 0, ImageText::Label)
    })
    .unwrap();
    assert!(matches!(result, Err(CoreError::Callback(_))));
}

fn query_dupe() -> Option<bool> {
    let mut supported = false;
    // SAFETY: The query writes one boolean during the callback.
    unsafe { callbacks::environment(RETRO_ENVIRONMENT_GET_CAN_DUPE, (&raw mut supported).cast()) }
        .then_some(supported)
}

#[test]
fn hostless_disc_status_preserves_negotiated_frame_duplication() {
    use retroflux_core::{
        AudioSink, AvInfo, AvSink, Control, Host, InputSource, StereoSample, VideoFrame, VideoSink,
    };

    #[derive(Default)]
    struct Sink {
        supported: bool,
        frames: usize,
        repeats: usize,
    }
    impl VideoSink for Sink {
        fn submit_frame(&mut self, _: VideoFrame<'_>) {
            self.frames += 1;
        }
        fn supports_repeat(&self) -> bool {
            self.supported
        }
        fn repeat_frame(&mut self) -> bool {
            self.repeats += 1;
            self.supported && self.frames > 0
        }
    }
    impl AudioSink for Sink {
        fn write_samples(&mut self, _: &[StereoSample]) -> usize {
            unreachable!()
        }
    }
    impl AvSink for Sink {
        fn configure(&mut self, _: AvInfo) -> bool {
            unreachable!()
        }
    }
    impl InputSource for Sink {
        fn poll(&mut self) {
            unreachable!()
        }
        fn state(&self, _: u32, _: Control) -> i16 {
            unreachable!()
        }
    }
    for supported in [false, true] {
        let mut env = register(EXT);
        let mut video = Sink {
            supported,
            ..Sink::default()
        };
        let mut host = Host {
            video: &mut video,
            audio: &mut Sink::default(),
            input: &mut Sink::default(),
            av: &mut Sink::default(),
        };
        invoke(&mut env, Some(&mut host), true, || {
            assert_eq!(query_dupe(), Some(supported));
            static PIXEL: u16 = 0;
            // SAFETY: One packed 16-bit pixel in the default format.
            unsafe { callbacks::video((&raw const PIXEL).cast(), 1, 1, 2) };
        })
        .unwrap();
        DRIVE.with_borrow_mut(|d| d.on_count = Some(RETRO_ENVIRONMENT_GET_CAN_DUPE));
        assert_eq!(status(&mut env).unwrap().unwrap().count, 3);
        let repeat = invoke(&mut env, Some(&mut host), true, || {
            // SAFETY: Null requests duplication and has no readable payload.
            unsafe { callbacks::video(ptr::null(), 1, 1, 2) };
        });
        assert_eq!(DRIVE.with_borrow(|d| d.can_dupe), Some(supported));
        assert_eq!(repeat.is_ok(), supported);
        assert_eq!((video.frames, video.repeats), (1, usize::from(supported)));
    }
}
