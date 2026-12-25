use std::cell::Cell;
use std::ffi::c_void;

use super::{glow, read_pair};

thread_local! {
    static SKIP: Cell<i32> = const { Cell::new(3) };
    static BUFFER: Cell<u32> = const { Cell::new(7) };
}

extern "system" fn string(name: u32) -> *const u8 {
    match name {
        glow::VERSION => c"OpenGL ES 2.0 Test".as_ptr().cast(),
        glow::EXTENSIONS => c"GL_NV_pack_subimage GL_NV_pixel_buffer_object"
            .as_ptr()
            .cast(),
        _ => std::ptr::null(),
    }
}

unsafe extern "system" fn integer(name: u32, value: *mut i32) {
    // SAFETY: The probe queries only scalar integer state.
    unsafe {
        *value = match name {
            glow::PACK_SKIP_PIXELS => SKIP.get(),
            glow::PIXEL_PACK_BUFFER_BINDING => BUFFER.get() as i32,
            _ => 0,
        };
    }
}

extern "system" fn store(name: u32, value: i32) {
    if name == glow::PACK_SKIP_PIXELS {
        SKIP.set(value);
    }
}

extern "system" fn bind(target: u32, name: u32) {
    if target == glow::PIXEL_PACK_BUFFER {
        BUFFER.set(name);
    }
}

unsafe extern "system" fn read(_: i32, _: i32, _: i32, _: i32, _: u32, _: u32, dst: *mut c_void) {
    if SKIP.get() == 0 && BUFFER.get() == 0 {
        // SAFETY: read_pair supplies exactly eight writable bytes. Never
        // emulate a driver writing past that array with an inherited offset.
        unsafe { dst.write_bytes(0xff, 8) };
    }
}

extern "system" fn no_error() -> u32 {
    glow::NO_ERROR
}

#[test]
fn es2_probe_isolates_optional_pack_state() {
    // SAFETY: Each stub has the named GLES procedure's ABI. The only calls
    // are context queries and the synchronous two-pixel read.
    let gl = unsafe {
        glow::Context::from_loader_function(|name| match name {
            "glGetError" => no_error as *const c_void,
            "glGetString" => string as *const c_void,
            "glGetIntegerv" => integer as *const c_void,
            "glPixelStorei" => store as *const c_void,
            "glBindBuffer" => bind as *const c_void,
            "glReadPixels" => read as *const c_void,
            _ => std::ptr::null(),
        })
    };
    assert_eq!(read_pair(&gl, 0).unwrap(), u32::MAX);
    assert_eq!((SKIP.get(), BUFFER.get()), (3, 7));
}
