//! Desktop GL side of the single-device Vulkan handoff. Tokens and entry points:
//! https://registry.khronos.org/OpenGL/extensions/EXT/EXT_external_objects.txt
//! https://registry.khronos.org/OpenGL/extensions/EXT/EXT_external_objects_fd.txt

use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::ptr;

use glow::HasContext;

use super::Target;

#[cfg(test)]
mod tests;

type Lookup<'a> = &'a dyn Fn(&str) -> Option<extern "system" fn()>;

const TEXTURE_TILING_EXT: u32 = 0x9580;
const DEDICATED_MEMORY_OBJECT_EXT: u32 = 0x9581;
const LINEAR_TILING_EXT: i32 = 0x9585;
const HANDLE_TYPE_OPAQUE_FD_EXT: u32 = 0x9586;
const LAYOUT_GENERAL_EXT: u32 = 0x958d;
const NUM_DEVICE_UUIDS_EXT: u32 = 0x9596;
const DEVICE_UUID_EXT: u32 = 0x9597;
const DRIVER_UUID_EXT: u32 = 0x9598;

type Delete = unsafe extern "system" fn(i32, *const u32);
type Barrier = unsafe extern "system" fn(u32, u32, *const u32, u32, *const u32, *const u32);

macro_rules! load {
    ($lookup:expr, $name:literal, $signature:ty) => {{
        let address = $lookup($name).ok_or(concat!("missing ", $name))?;
        // SAFETY: Each literal is paired with its GL extension ABI below.
        // Hardware keeps the EGL dispatch library mapped for the session.
        unsafe { std::mem::transmute::<extern "system" fn(), $signature>(address) }
    }};
}

pub(super) struct Blitter {
    width: i32,
    height: i32,
    framebuffer: glow::Framebuffer,
    texture: glow::Texture,
    memory: u32,
    semaphores: [u32; 2],
    wait: Barrier,
    signal: Barrier,
    delete_memory: Delete,
    delete_semaphores: Delete,
}

fn check(target: &Target, operation: &str) -> Result<(), String> {
    let error = target.error_code()?;
    if error == glow::NO_ERROR {
        Ok(())
    } else {
        Err(format!("{operation}: GL error 0x{error:04x}"))
    }
}

unsafe fn verify_device(
    target: &Target,
    lookup: Lookup<'_>,
    device_uuid: [u8; 16],
    driver_uuid: [u8; 16],
) -> Result<(), String> {
    let gl = &target.gl;
    for extension in [
        "GL_EXT_memory_object",
        "GL_EXT_memory_object_fd",
        "GL_EXT_semaphore",
        "GL_EXT_semaphore_fd",
    ] {
        if !gl.supported_extensions().contains(extension) {
            return Err(format!("missing {extension}"));
        }
    }
    let driver_id = load!(
        lookup,
        "glGetUnsignedBytevEXT",
        unsafe extern "system" fn(u32, *mut u8)
    );
    let device_id = load!(
        lookup,
        "glGetUnsignedBytei_vEXT",
        unsafe extern "system" fn(u32, u32, *mut u8)
    );
    let mut driver = [0; 16];
    let mut device = [0; 16];
    // SAFETY: The context is current and each query writes UUID_SIZE_EXT bytes.
    unsafe {
        let count = gl.get_parameter_i32(NUM_DEVICE_UUIDS_EXT);
        check(target, "querying GL device count")?;
        if count != 1 {
            return Err("GL interop requires exactly one physical device".into());
        }
        driver_id(DRIVER_UUID_EXT, driver.as_mut_ptr());
        device_id(DEVICE_UUID_EXT, 0, device.as_mut_ptr());
    }
    check(target, "querying GL UUIDs")?;
    if driver != driver_uuid || device != device_uuid {
        return Err("GL and Vulkan device or driver UUID mismatch".into());
    }
    Ok(())
}

impl Blitter {
    /// `lookup` must return the named GL functions for the current target.
    /// Handles must describe a dedicated linear RGBA8 image at offset zero
    /// and two binary semaphores.
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn new(
        target: &Target,
        lookup: Lookup<'_>,
        width: u32,
        height: u32,
        memory: OwnedFd,
        allocation_size: u64,
        ready: OwnedFd,
        done: OwnedFd,
        device_uuid: [u8; 16],
        driver_uuid: [u8; 16],
    ) -> Result<Self, String> {
        let gl = &target.gl;
        // SAFETY: The caller supplies the current target's extension dispatch.
        unsafe { verify_device(target, lookup, device_uuid, driver_uuid)? };
        // SAFETY: Desktop GL is current throughout construction.
        let limit = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) } as u32;
        check(target, "querying GL texture limit")?;
        if width == 0
            || height == 0
            || width > limit
            || height > limit
            || u64::from(width) * u64::from(height) > allocation_size / 4
        {
            return Err("invalid GL interop image size".into());
        }
        type Generate = unsafe extern "system" fn(i32, *mut u32);
        let create_memory = load!(lookup, "glCreateMemoryObjectsEXT", Generate);
        let parameter = load!(
            lookup,
            "glMemoryObjectParameterivEXT",
            unsafe extern "system" fn(u32, u32, *const i32)
        );
        let import_memory = load!(
            lookup,
            "glImportMemoryFdEXT",
            unsafe extern "system" fn(u32, u64, u32, i32)
        );
        let storage = load!(
            lookup,
            "glTexStorageMem2DEXT",
            unsafe extern "system" fn(u32, i32, u32, i32, i32, u32, u64)
        );
        let gen_semaphores = load!(lookup, "glGenSemaphoresEXT", Generate);
        let import_semaphore = load!(
            lookup,
            "glImportSemaphoreFdEXT",
            unsafe extern "system" fn(u32, u32, i32)
        );
        let wait = load!(lookup, "glWaitSemaphoreEXT", Barrier);
        let signal = load!(lookup, "glSignalSemaphoreEXT", Barrier);
        let delete_memory = load!(lookup, "glDeleteMemoryObjectsEXT", Delete);
        let delete_semaphores = load!(lookup, "glDeleteSemaphoresEXT", Delete);

        // SAFETY: All dispatch and device checks precede the first import. Zero
        // names are ignored by both EXT deletion functions on partial failure.
        unsafe {
            let texture = gl.create_texture().inspect_err(|_| {
                let _ = target.error_code();
            })?;
            let framebuffer = gl.create_framebuffer().inspect_err(|_| {
                if target.error_code().is_ok() {
                    gl.delete_texture(texture);
                }
            })?;
            let mut blitter = Self {
                width: width as i32,
                height: height as i32,
                framebuffer,
                texture,
                memory: 0,
                semaphores: [0; 2],
                wait,
                signal,
                delete_memory,
                delete_semaphores,
            };
            let previous_texture = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            let previous_draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let result = (|| -> Result<(), String> {
                create_memory(1, &mut blitter.memory);
                gen_semaphores(2, blitter.semaphores.as_mut_ptr());
                parameter(blitter.memory, DEDICATED_MEMORY_OBJECT_EXT, &1);
                check(target, "creating GL external objects")?;

                // Only a successful import consumes its fd. Check each call in
                // isolation so an unrelated GL error cannot cause a double close.
                import_memory(
                    blitter.memory,
                    allocation_size,
                    HANDLE_TYPE_OPAQUE_FD_EXT,
                    memory.as_raw_fd(),
                );
                check(target, "importing GL memory")?;
                let _ = memory.into_raw_fd();
                for (name, fd) in blitter.semaphores.into_iter().zip([ready, done]) {
                    import_semaphore(name, HANDLE_TYPE_OPAQUE_FD_EXT, fd.as_raw_fd());
                    check(target, "importing GL semaphore")?;
                    let _ = fd.into_raw_fd();
                }

                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_parameter_i32(glow::TEXTURE_2D, TEXTURE_TILING_EXT, LINEAR_TILING_EXT);
                storage(
                    glow::TEXTURE_2D,
                    1,
                    glow::RGBA8,
                    blitter.width,
                    blitter.height,
                    blitter.memory,
                    0,
                );
                check(target, "binding external GL texture storage")?;
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(
                    glow::DRAW_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(texture),
                    0,
                );
                let status = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
                check(target, "attaching external GL texture")?;
                if status != glow::FRAMEBUFFER_COMPLETE {
                    return Err(format!("incomplete GL interop framebuffer: 0x{status:04x}"));
                }
                Ok(())
            })();
            // Even a failed import normally restores state. Once loss is
            // reported, neither restoration nor explicit deletion is valid.
            if !target.lost.get() {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, previous_draw);
                gl.bind_texture(glow::TEXTURE_2D, previous_texture);
            }
            if let Err(error) = result.and(check(target, "restoring GL bindings")) {
                blitter.destroy(target);
                return Err(error);
            }
            Ok(blitter)
        }
    }

    /// Vulkan must have submitted the release and ready signal. On error retire
    /// this pair: never submit a Vulkan wait for an unconfirmed done signal.
    pub(super) unsafe fn blit(&self, target: &Target, flip_y: bool) -> Result<(), &'static str> {
        let gl = &target.gl;
        let source = target.framebuffer;
        let texture = self.texture.0.get();
        let [ready, done] = self.semaphores;
        let (y0, y1) = if flip_y {
            (self.height, 0)
        } else {
            (0, self.height)
        };
        // SAFETY: The owning context is current. Each barrier names exactly the
        // imported texture, with no buffer barriers and one matching layout.
        unsafe {
            if !target.no_error()? {
                return Err("GL error before interop wait");
            }
            (self.wait)(ready, 0, ptr::null(), 1, &texture, &LAYOUT_GENERAL_EXT);
            if !target.no_error()? {
                return Err("GL interop wait failed");
            }
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let srgb = gl.is_enabled(glow::FRAMEBUFFER_SRGB);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            // Blits only use viewport zero. Non-indexed Disable would change
            // every scissor enable on contexts with viewport arrays.
            let indexed = (gl.version().major, gl.version().minor) >= (4, 1)
                || gl.supported_extensions().contains("GL_ARB_viewport_array");
            if scissor {
                if indexed {
                    gl.disable_draw_buffer(glow::SCISSOR_TEST, 0);
                } else {
                    gl.disable(glow::SCISSOR_TEST);
                }
            }
            if srgb {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
            if read != Some(source) {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(source));
            }
            let buffer = gl.get_parameter_i32(glow::READ_BUFFER) as u32;
            if buffer != glow::COLOR_ATTACHMENT0 {
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.framebuffer));
            gl.blit_framebuffer(
                0,
                0,
                self.width,
                self.height,
                0,
                y0,
                self.width,
                y1,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            if buffer != glow::COLOR_ATTACHMENT0 {
                gl.read_buffer(buffer);
            }
            if read != Some(source) {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            if srgb {
                gl.enable(glow::FRAMEBUFFER_SRGB);
            }
            if scissor {
                if indexed {
                    gl.enable_draw_buffer(glow::SCISSOR_TEST, 0);
                } else {
                    gl.enable(glow::SCISSOR_TEST);
                }
            }
            let copied = target.no_error()?;
            // Balance a successful wait even when the copy failed.
            // EXT_external_objects §4.2.4: SignalSemaphoreEXT flushes the stream.
            (self.signal)(done, 0, ptr::null(), 1, &texture, &LAYOUT_GENERAL_EXT);
            if !target.no_error()? {
                return Err("GL interop signal failed");
            }
            if !copied {
                return Err("GL interop framebuffer blit failed");
            }
        }
        Ok(())
    }

    /// Call exactly once with the owning context current, after final use.
    pub(super) unsafe fn destroy(&self, target: &Target) {
        if target.lost.get() {
            return;
        }
        let gl = &target.gl;
        // SAFETY: The caller owns these names and keeps the dispatch table live.
        unsafe {
            gl.delete_framebuffer(self.framebuffer);
            gl.delete_texture(self.texture);
            (self.delete_memory)(1, &self.memory);
            (self.delete_semaphores)(2, self.semaphores.as_ptr());
        }
    }
}
