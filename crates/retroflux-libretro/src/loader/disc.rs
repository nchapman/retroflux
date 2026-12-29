use std::ffi::{CStr, c_void};
use std::rc::Rc;

use retroflux_libretro_sys::*;

use super::{callbacks::invoke, environment::Environment};
use crate::CoreError;

/// Copy only hooks for querying and selecting existing images.
pub(super) struct DiscControl {
    set_ejected: unsafe extern "C" fn(bool) -> bool,
    ejected: unsafe extern "C" fn() -> bool,
    index: unsafe extern "C" fn() -> u32,
    set_index: unsafe extern "C" fn(u32) -> bool,
    count: unsafe extern "C" fn() -> u32,
    label: retro_get_image_label_t,
    path: retro_get_image_path_t,
    initial: retro_set_initial_image_t,
}

impl DiscControl {
    pub(super) unsafe fn read(cmd: u32, data: *mut c_void) -> Option<Rc<Self>> {
        macro_rules! copy_hooks {
            ($table:ident, $label:expr, $path:expr, $initial:expr) => {{
                Some(Rc::new(Self {
                    set_ejected: $table.set_eject_state?,
                    ejected: $table.get_eject_state?,
                    index: $table.get_image_index?,
                    set_index: $table.set_image_index?,
                    count: $table.get_num_images?,
                    label: $label,
                    path: $path,
                    initial: $initial,
                }))
            }};
        }
        // SAFETY: The environment command identifies the live table type. Null
        // deregisters either version; incomplete tables also disable switching.
        unsafe {
            match cmd {
                RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE => {
                    let table = data.cast::<retro_disk_control_callback>().as_ref()?;
                    copy_hooks!(table, None, None, None)
                }
                RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                    let table = data.cast::<retro_disk_control_ext_callback>().as_ref()?;
                    copy_hooks!(
                        table,
                        table.get_image_label,
                        table.get_image_path,
                        table.set_initial_image
                    )
                }
                _ => None,
            }
        }
    }

    fn registered(env: &Environment) -> Result<Rc<Self>, CoreError> {
        env.discs
            .clone()
            .ok_or(CoreError::Disc("switching unavailable"))
    }

    fn call<T>(
        self: &Rc<Self>,
        env: &mut Environment,
        f: impl FnOnce() -> T,
    ) -> Result<T, CoreError> {
        let value = invoke(env, None, false, f)?;
        if env.shutdown {
            return Err(CoreError::Shutdown);
        }
        // A callback can replace or unregister its own interface. Never finish
        // a transaction using stale hooks or a different drive.
        if !env.discs.as_ref().is_some_and(|d| Rc::ptr_eq(self, d)) {
            return Err(CoreError::Disc("interface changed during operation"));
        }
        Ok(value)
    }
}

/// Available images in a loaded core's drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscStatus {
    /// Zero-based mounted image, absent when the tray is open or empty.
    pub current: Option<u32>,
    pub count: u32,
}

pub(super) fn status(env: &mut Environment) -> Result<Option<DiscStatus>, CoreError> {
    optional(read_status(env))
}

// A missing or withdrawn interface makes a read unavailable, but routing
// failures and shutdown must still reach the session.
fn optional<T>(result: Result<T, CoreError>) -> Result<Option<T>, CoreError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(CoreError::Disc(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_status(env: &mut Environment) -> Result<DiscStatus, CoreError> {
    let disc = DiscControl::registered(env)?;
    // SAFETY: Active loaded session; call routes each registered hook and
    // checks that the registration survives before the next call.
    unsafe {
        let count = disc.call(env, || (disc.count)())?;
        if count == 0 {
            return Err(CoreError::Disc("no images available"));
        }
        // An open tray can still report the last selected image, including
        // after a refused close. Keep the picker available for a retry.
        let current = if disc.call(env, || (disc.ejected)())? {
            None
        } else {
            let index = disc.call(env, || (disc.index)())?;
            (index < count).then_some(index)
        };
        Ok(DiscStatus { current, count })
    }
}

/// Start with the disc that was in the drive last time. Call this between
/// `retro_init` and loading. The core compares the path with its playlist, and
/// starts normally if they differ, so a refusal needs no handling.
/// RetroArch 69a4f0e, disk_control_interface.c:680-745, does the same.
pub(super) fn set_initial(env: &mut Environment, index: u32, path: &CStr) -> Result<(), CoreError> {
    let Some(disc) = env.discs.clone() else {
        return Ok(());
    };
    let Some(set) = disc.initial else {
        return Ok(());
    };
    // SAFETY: The core is initialized, and the path outlives this call.
    let result = disc.call(env, || unsafe { set(index, path.as_ptr()) });
    optional(result).map(|_| ())
}

pub(super) enum ImageText {
    Label,
    Path,
}

pub(super) fn image_text(
    env: &mut Environment,
    index: u32,
    field: ImageText,
) -> Result<Option<String>, CoreError> {
    optional(read_image_text(env, index, field))
}

fn read_image_text(
    env: &mut Environment,
    index: u32,
    field: ImageText,
) -> Result<String, CoreError> {
    let disc = DiscControl::registered(env)?;
    let get = match field {
        ImageText::Label => disc.label,
        ImageText::Path => disc.path,
    }
    .ok_or(CoreError::Disc("image metadata unavailable"))?;
    // Nonzero fill requires the core itself to terminate the string.
    let mut bytes = [0xff; 4096];
    // SAFETY: Routed calls check the registration after each hook. The output
    // buffer is writable for exactly the byte count passed to the core.
    unsafe {
        if index >= disc.call(env, || (disc.count)())? {
            return Err(CoreError::Disc("image index out of range"));
        }
        if !disc.call(env, || get(index, bytes.as_mut_ptr().cast(), bytes.len()))? {
            return Err(CoreError::Disc("image metadata unavailable"));
        }
    }
    CStr::from_bytes_until_nul(&bytes)
        .ok()
        .and_then(|s| s.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(CoreError::Disc("invalid image metadata"))
}

pub(super) fn change(env: &mut Environment, index: u32) -> Result<(), CoreError> {
    let disc = DiscControl::registered(env)?;
    // SAFETY: Same routed lifetime as status. Only select an in-range image
    // after confirming the tray is open, including when retrying a failed close.
    unsafe {
        let count = disc.call(env, || (disc.count)())?;
        if index >= count {
            return Err(CoreError::Disc("image index out of range"));
        }
        let old = disc.call(env, || (disc.index)())?;
        if !disc.call(env, || (disc.ejected)())? {
            if old == index {
                return Ok(());
            }
            if !disc.call(env, || (disc.set_ejected)(true))?
                || !disc.call(env, || (disc.ejected)())?
            {
                return Err(CoreError::Disc("could not eject disc"));
            }
        }
        let selected = old == index || disc.call(env, || (disc.set_index)(index))?;
        // A failed insertion can partially change the drive. Also roll back a
        // different valid image reported despite success. Some drives report
        // no image while open, so verify the final index after closing too.
        let actual = disc.call(env, || (disc.index)())?;
        if (!selected || (actual < count && actual != index))
            && old < count
            && actual != old
            && disc.call(env, || (disc.ejected)())?
        {
            disc.call(env, || (disc.set_index)(old))?;
        }
        if !disc.call(env, || (disc.set_ejected)(false))? || disc.call(env, || (disc.ejected)())? {
            return Err(CoreError::Disc("could not close disc tray"));
        }
        if !selected || disc.call(env, || (disc.index)())? != index {
            return Err(CoreError::Disc("could not select disc"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
