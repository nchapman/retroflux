use std::ffi::c_void;
use std::rc::Rc;

use retroflux_libretro_sys::*;

use super::{callbacks::invoke, environment::Environment};
use crate::CoreError;

/// Only the operations needed to select an existing image. Neither the core's
/// table nor its optional path, label or playlist editing hooks are retained.
pub(super) struct DiscControl {
    set_ejected: unsafe extern "C" fn(bool) -> bool,
    ejected: unsafe extern "C" fn() -> bool,
    index: unsafe extern "C" fn() -> u32,
    set_index: unsafe extern "C" fn(u32) -> bool,
    count: unsafe extern "C" fn() -> u32,
}

impl DiscControl {
    pub(super) unsafe fn read(cmd: u32, data: *mut c_void) -> Option<Rc<Self>> {
        macro_rules! copy_hooks {
            ($table:ty) => {{
                let table = data.cast::<$table>().as_ref()?;
                Some(Rc::new(Self {
                    set_ejected: table.set_eject_state?,
                    ejected: table.get_eject_state?,
                    index: table.get_image_index?,
                    set_index: table.set_image_index?,
                    count: table.get_num_images?,
                }))
            }};
        }
        // SAFETY: The environment command identifies the live table type. Null
        // deregisters either version; incomplete tables also disable switching.
        unsafe {
            match cmd {
                RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE => {
                    copy_hooks!(retro_disk_control_callback)
                }
                RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                    copy_hooks!(retro_disk_control_ext_callback)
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
    match read_status(env) {
        Ok(status) => Ok(Some(status)),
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
        // Even if insertion failed, try to leave the original disc mounted.
        if !selected
            && old < count
            && disc.call(env, || (disc.index)())? != old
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
