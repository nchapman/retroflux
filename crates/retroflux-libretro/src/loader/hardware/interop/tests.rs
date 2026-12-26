use super::*;
use std::cell::Cell;
use std::fs::File;

thread_local! {
    static ERROR: Cell<u32> = const { Cell::new(glow::NO_ERROR) };
    static FAIL: Cell<&'static str> = const { Cell::new("") };
    static DELETES: Cell<usize> = const { Cell::new(0) };
    static SIGNALS: Cell<usize> = const { Cell::new(0) };
    static DESTROYS: Cell<usize> = const { Cell::new(0) };
    static QUERIES: Cell<usize> = const { Cell::new(0) };
}

fn inject(stage: &str) {
    if FAIL.get() == stage {
        ERROR.set(glow::CONTEXT_LOST);
    }
}
extern "system" fn error() -> u32 {
    QUERIES.set(QUERIES.get() + 1);
    ERROR.take()
}
extern "system" fn string(name: u32) -> *const u8 {
    if name == glow::VERSION {
        c"2.1".as_ptr().cast()
    } else {
        c"GL_EXT_memory_object GL_EXT_memory_object_fd GL_EXT_semaphore GL_EXT_semaphore_fd"
            .as_ptr()
            .cast()
    }
}
extern "system" fn integer(name: u32, value: *mut i32) {
    // SAFETY: All tested queries write a single integer.
    unsafe {
        *value = if name == glow::READ_BUFFER {
            glow::COLOR_ATTACHMENT0 as i32
        } else {
            1
        }
    };
}
extern "system" fn generate(_: i32, name: *mut u32) {
    // SAFETY: The output array always contains at least one name.
    unsafe { *name = 1 };
}
extern "system" fn delete(_: i32, _: *const u32) {
    DELETES.set(DELETES.get() + 1);
}
extern "system" fn bind(_: u32, _: u32) {}
extern "system" fn enabled(_: u32) -> u8 {
    0
}
extern "system" fn copy(
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    inject("blit");
    if FAIL.get() == "ordinary" {
        ERROR.set(glow::INVALID_OPERATION);
    }
}
extern "system" fn wait(_: u32, _: u32, _: *const u32, _: u32, _: *const u32, _: *const u32) {
    inject("wait");
}
extern "system" fn signal(_: u32, _: u32, _: *const u32, _: u32, _: *const u32, _: *const u32) {
    SIGNALS.set(SIGNALS.get() + 1);
    inject("signal");
}
extern "C" fn destroy() {
    DESTROYS.set(DESTROYS.get() + 1);
}

fn target() -> Target {
    // SAFETY: Only the listed GL calls are reached, with matching ABIs.
    let gl = unsafe {
        glow::Context::from_loader_function(|name| match name {
            "glGetString" => string as *const _,
            "glGetIntegerv" => integer as *const _,
            "glGetError" => error as *const _,
            "glGenTextures" | "glGenFramebuffers" => generate as *const _,
            "glDeleteTextures" | "glDeleteFramebuffers" => delete as *const _,
            "glBindFramebuffer" | "glBindTexture" => bind as *const _,
            "glIsEnabled" => enabled as *const _,
            "glBlitFramebuffer" => copy as *const _,
            _ => ptr::null(),
        })
    };
    Target {
        gl,
        lost: Cell::new(false),
        framebuffer: glow::NativeFramebuffer(1.try_into().unwrap()),
        attachments: vec![],
        pack_row_bytes: false,
        pack_invert: false,
        width: 1,
        height: 1,
    }
}

fn assert_revoked(target: &Target) {
    assert_eq!(ERROR.get(), glow::NO_ERROR);
    assert_eq!(DELETES.get(), 0);
    assert!(target.lost.get());
    let queries = QUERIES.get();
    assert!(target.read(1, 1, &mut [0; 4], false).is_err());
    assert_eq!(QUERIES.get(), queries, "fallback must not even query GL");
    if let Some(callback) = target.destroy_callback(Some(destroy)) {
        // SAFETY: The callback only updates the test counter.
        unsafe { callback() };
    }
    assert_eq!(DESTROYS.get(), 0);
}

#[test]
fn import_loss_skips_partial_cleanup() {
    extern "system" fn driver(_: u32, _: *mut u8) {}
    extern "system" fn device(_: u32, _: u32, _: *mut u8) {}
    extern "system" fn parameter(_: u32, _: u32, _: *const i32) {}
    extern "system" fn import(_: u32, _: u64, _: u32, _: i32) {
        inject("import");
    }
    extern "system" fn storage(_: u32, _: i32, _: u32, _: i32, _: i32, _: u32, _: u64) {}
    extern "system" fn semaphore(_: u32, _: u32, _: i32) {}
    let target = target();
    FAIL.set("import");
    let fd = || File::open("/dev/null").unwrap().into();
    let lookup = |name: &str| {
        let address: *const () = match name {
            "glGetUnsignedBytevEXT" => driver as _,
            "glGetUnsignedBytei_vEXT" => device as _,
            "glCreateMemoryObjectsEXT" | "glGenSemaphoresEXT" => generate as _,
            "glMemoryObjectParameterivEXT" => parameter as _,
            "glImportMemoryFdEXT" => import as _,
            "glDeleteMemoryObjectsEXT" | "glDeleteSemaphoresEXT" => delete as _,
            "glTexStorageMem2DEXT" => storage as _,
            "glImportSemaphoreFdEXT" => semaphore as _,
            "glWaitSemaphoreEXT" => wait as _,
            "glSignalSemaphoreEXT" => signal as _,
            _ => return None,
        };
        // SAFETY: Erase each matching extension ABI as EGL does.
        Some(unsafe { std::mem::transmute::<*const (), extern "system" fn()>(address) })
    };
    // SAFETY: The fake import rejects the fd without consuming it.
    let result = unsafe {
        Blitter::new(
            &target,
            &lookup,
            1,
            1,
            fd(),
            4,
            fd(),
            fd(),
            [0; 16],
            [0; 16],
        )
    };
    assert!(result.is_err());
    assert_revoked(&target);
}

#[test]
fn loss_stops_handoff_but_ordinary_copy_errors_balance_wait() {
    for stage in ["wait", "blit", "signal", "ordinary"] {
        let target = target();
        FAIL.set(stage);
        SIGNALS.set(0);
        let blitter = Blitter {
            width: 1,
            height: 1,
            framebuffer: target.framebuffer,
            texture: glow::NativeTexture(1.try_into().unwrap()),
            memory: 1,
            semaphores: [1, 2],
            wait,
            signal,
            delete_memory: delete,
            delete_semaphores: delete,
        };
        // SAFETY: All calls dispatch to the thread-local test driver.
        let result = unsafe { blitter.blit(&target, false) };
        assert!(result.is_err());
        assert_eq!(
            SIGNALS.get(),
            usize::from(matches!(stage, "signal" | "ordinary")),
            "{stage}"
        );
        // SAFETY: The target and all names belong to the same fake driver.
        unsafe { blitter.destroy(&target) };
        if stage == "ordinary" {
            assert!(!target.lost.get());
            assert_eq!(DELETES.get(), 4);
        } else {
            assert_revoked(&target);
        }
    }
}
