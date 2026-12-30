//! Adapter parity using a sparse image larger than the frontend's memory limit.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "../../../tests/support/mod.rs"]
mod support;

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{Read, Seek, SeekFrom, Write};
use std::{fs, ptr};

use retroflux_libretro_export::{export_core, sys};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, Firmware, FirmwareRequirement, FrameContext,
    Geometry, NativeSession, PathContent, Step,
};

const OFFSET: u64 = 256 * 1024 * 1024;
// BLAKE3 test vector for "abc" (the untagged firmware bytes).
const BOOT: [u8; 32] = [
    0x64, 0x37, 0xb3, 0xac, 0x38, 0x46, 0x51, 0x33, 0xff, 0xb6, 0x3b, 0x75, 0x27, 0x3a, 0x8d, 0xb5,
    0x48, 0xc5, 0x58, 0x46, 0x5d, 0x79, 0xdb, 0x03, 0xfd, 0x35, 0x9c, 0x6c, 0xd5, 0xbd, 0x9d, 0x85,
];

struct Disc(Vec<u8>);

impl Emulator for Disc {
    const INFO: CoreInfo = CoreInfo {
        name: "Disc",
        version: "1",
        extensions: &["chd"],
        supports_no_content: false,
    };
    const NEED_FULLPATH: bool = true;
    const BLOCK_EXTRACT: bool = true;
    const FIRMWARE: &'static [FirmwareRequirement] = &[FirmwareRequirement {
        name: "boot.bin",
        size: 3,
        required: true,
    }];
    const FIRMWARE_BLAKE3: &'static [(&'static str, [u8; 32])] = &[("boot.bin", BOOT)];
    fn load(_: Content<'_>) -> Result<Self, CoreError> {
        Err("expected file".into())
    }
    fn load_path(
        mut content: PathContent,
        _: &[(&str, &str)],
        firmware: Firmware<'_>,
    ) -> Result<Self, CoreError> {
        assert_eq!(content.file.stream_position()?, 0);
        if content.size != OFFSET + 3 {
            return Err("invalid image size".into());
        }
        let mut ram = content.content_id()?.to_vec();
        assert_eq!(content.file.stream_position()?, 0);
        ram.extend_from_slice(firmware.get("boot.bin").unwrap());
        content.file.seek(SeekFrom::Start(OFFSET - 1))?;
        let mut boundary = [0; 4];
        content.file.read_exact(&mut boundary)?;
        ram.extend(boundary);
        Ok(Self(ram))
    }
    fn system_ram(&self) -> &[u8] {
        &self.0
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 44100.,
        }
    }
    fn reset(&mut self) {}
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
}

export_core!(Disc, Xrgb1555);

// SAFETY: declarations match generated entry points.
unsafe extern "C" {
    fn retro_get_system_info(out: *mut sys::retro_system_info);
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_init();
    fn retro_load_game(game: *const sys::retro_game_info) -> bool;
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_unload_game();
    fn retro_deinit();
}

thread_local! {
    static DIRECTORY: Cell<*const c_char> = const { Cell::new(ptr::null()) };
}

unsafe extern "C" fn environment(cmd: u32, data: *mut c_void) -> bool {
    if cmd != sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY {
        return false;
    }
    // SAFETY: writable pointer slot; directory lives through deinit.
    unsafe { data.cast::<*const c_char>().write(DIRECTORY.get()) };
    true
}

#[test]
fn full_path_and_pinned_firmware_reach_the_same_constructor() {
    let dir = support::TestDir::new("fullpath");
    let path = dir.0.join("first.CHD");
    let mut image = fs::File::create(&path).unwrap();
    image.seek(SeekFrom::Start(OFFSET)).unwrap();
    image.write_all(b"xyz").unwrap();
    drop(image);
    let files = [("boot.bin", b"abc".as_slice())];
    type Native = NativeSession<Disc>;
    assert!(Native::load_with_firmware(Content::Bytes(&[]), &[], &files).is_err());
    assert!(Native::load_path(&path, &[], &[]).is_err());
    assert!(Native::load_path(&path, &[], &[("boot.bin", b"abd")]).is_err());
    let native = Native::load_path(&path, &[], &files).unwrap();
    let expected = retroflux_recording::content_id(Some(fs::File::open(&path).unwrap())).unwrap();
    assert_eq!(&native.system_ram()[..32], &expected);
    assert_eq!(&native.system_ram()[32..], b"abc\0xyz");

    let renamed = dir.0.join("second.chd");
    fs::rename(path, &renamed).unwrap();
    let root = CString::new(dir.0.to_str().unwrap()).unwrap();
    DIRECTORY.set(root.as_ptr());
    let boot = dir.0.join("boot.bin");
    let name = CString::new(renamed.to_str().unwrap()).unwrap();
    let mut game = sys::retro_game_info {
        path: name.as_ptr(),
        data: ptr::null(),
        size: usize::MAX,
        meta: ptr::null(),
    };
    // SAFETY: single owner, live C strings and aligned structs throughout. The
    // ABI explicitly ignores data/size in this mode. Read RAM before unload.
    unsafe {
        let mut info = std::mem::MaybeUninit::uninit();
        retro_get_system_info(info.as_mut_ptr());
        let info = info.assume_init();
        assert!(info.need_fullpath && info.block_extract);
        assert_eq!(CStr::from_ptr(info.valid_extensions), c"chd");
        retro_set_environment(Some(environment));
        retro_init();
        assert!(!retro_load_game(&game));
        fs::write(&boot, b"abd").unwrap();
        assert!(!retro_load_game(&game));
        fs::write(&boot, b"abc").unwrap();
        assert!(!retro_load_game(ptr::null()));
        for invalid in [
            ptr::null(),
            c"".as_ptr(),
            c"\xff".as_ptr(),
            c"relative.chd".as_ptr(),
        ] {
            game.path = invalid;
            assert!(!retro_load_game(&game));
        }
        game.path = name.as_ptr();
        assert!(retro_load_game(&game));
        let id = sys::RETRO_MEMORY_SYSTEM_RAM;
        let len = retro_get_memory_size(id);
        assert_eq!(len, native.system_ram().len());
        let ram = retro_get_memory_data(id).cast::<u8>();
        assert!(!ram.is_null());
        assert_eq!(std::slice::from_raw_parts(ram, len), native.system_ram());
        retro_unload_game();
        retro_deinit();
    }
}

#[test]
fn identity_rewinds_the_same_handle_after_short_and_long_images() {
    let dir = support::TestDir::new("identity-length");
    let path = dir.0.join("disc.chd");
    fs::write(&path, b"disc").unwrap();
    let mut content = PathContent {
        file: fs::File::open(&path).unwrap(),
        size: 4,
        source: path.clone(),
    };
    for bytes in [b"di".as_slice(), b"disc!"] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            content.content_id().unwrap_err().to_string(),
            "content length changed while hashing"
        );
        assert_eq!(content.file.stream_position().unwrap(), 0);
    }
    fs::write(&path, b"disc").unwrap();
    fs::rename(&path, dir.0.join("moved.chd")).unwrap();
    fs::write(&path, b"fake").unwrap();
    content.file.seek(SeekFrom::Start(2)).unwrap();
    let expected = retroflux_recording::content_id(Some(&b"disc"[..])).unwrap();
    assert_eq!(content.content_id().unwrap(), expected);
    assert_eq!(content.file.stream_position().unwrap(), 0);
}

#[test]
fn reject_missing_empty_non_regular_wrong_extension_and_truncated_images() {
    let dir = support::TestDir::new("invalid-image");
    let load = |name: &str| {
        NativeSession::<Disc>::load_path(&dir.0.join(name), &[], &[("boot.bin", b"abc")])
            .err()
            .expect("invalid image accepted")
            .to_string()
    };
    let path = dir.0.join("bad.chd");
    assert!(!load("bad.chd").is_empty());
    fs::create_dir(&path).unwrap();
    assert_eq!(load("bad.chd"), "expected regular content file");
    fs::remove_dir(&path).unwrap();
    fs::write(&path, []).unwrap();
    assert_eq!(load("bad.chd"), "expected nonempty regular content file");
    fs::write(&path, b"short").unwrap();
    assert_eq!(load("bad.chd"), "invalid image size");
    fs::rename(path, dir.0.join("bad.bin")).unwrap();
    assert_eq!(load("bad.bin"), "unsupported content extension");
}
