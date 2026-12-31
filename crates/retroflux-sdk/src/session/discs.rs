use std::path::Path;

use super::NativeSession;
use crate::{CoreError, Emulator, PathContent};

/// Disc callbacks advertised before loading. A particular load may have no drive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscControl {
    /// No disc interface.
    #[default]
    None,
    /// Switch between existing images only.
    Fixed,
    /// Also implement [`DiscDrive::add`], [`DiscDrive::replace`] and [`DiscDrive::remove`].
    Editable,
}

/// Metadata for a populated playlist slot. Both strings are optional.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiscImage<'a> {
    pub path: Option<&'a str>,
    pub label: Option<&'a str>,
}

/// Replacement media follows the same delivery mode as the original load.
pub enum DiscContent<'a> {
    Bytes {
        data: &'a [u8],
        path: Option<&'a str>,
    },
    File(PathContent),
}

/// Core-owned playlist and drive. Start closed on image zero if present.
/// Mutations must preserve AV and storage sizes and leave the drive unchanged
/// on error. The SDK checks tray state and indices before calling them.
pub trait DiscDrive {
    fn ejected(&self) -> bool;
    /// Selected slot even while open; `None` means an empty tray.
    fn selected(&self) -> Option<u32>;
    /// Include unpopulated slots in the count.
    fn count(&self) -> u32;
    /// Return `None` for missing or unpopulated slots only.
    fn image(&self, index: u32) -> Option<DiscImage<'_>>;
    fn set_ejected(&mut self, open: bool) -> Result<(), CoreError>;
    fn select(&mut self, index: Option<u32>) -> Result<(), CoreError>;
    /// Start closed on this verified slot before execution, without a tray cycle.
    fn set_initial(&mut self, index: u32) -> Result<(), CoreError>;

    /// Append one unpopulated slot. Does not require an open tray.
    fn add(&mut self) -> Result<(), CoreError> {
        Err("fixed playlist".into())
    }
    fn replace(&mut self, _index: u32, _content: DiscContent<'_>) -> Result<(), CoreError> {
        Err("fixed playlist".into())
    }
    /// Compact the playlist, adjusting or clearing the selection as necessary.
    fn remove(&mut self, _index: u32) -> Result<(), CoreError> {
        Err("fixed playlist".into())
    }
}

impl<E: Emulator> NativeSession<E> {
    fn drive(&mut self) -> Result<&dyn DiscDrive, CoreError> {
        self.disc_drive()
            .ok_or_else(|| "no active disc drive".into())
    }

    fn edit_drive(
        &mut self,
        edit: impl FnOnce(&mut dyn DiscDrive) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        self.apply_fixed_av(true, |emu| {
            edit(emu.disc_drive().ok_or("disc drive disappeared")?)
        })
    }

    /// Before the first step or successful state restore, match the saved path
    /// exactly. A stale record selects image zero instead.
    pub fn set_initial_disc(&mut self, index: u32, path: &str) -> Result<(), CoreError> {
        if self.started || path.is_empty() || path.contains('\0') {
            return Err("invalid or late initial disc request".into());
        }
        let drive = self.drive()?;
        let index =
            if index < drive.count() && drive.image(index).and_then(|i| i.path) == Some(path) {
                index
            } else {
                0
            };
        if drive.count() == 0 || drive.image(index).is_none() {
            return Ok(());
        }
        self.edit_drive(|drive| drive.set_initial(index))
    }

    /// Open (`true`) or close (`false`) without changing the selection.
    pub fn set_disc_ejected(&mut self, open: bool) -> Result<(), CoreError> {
        if self.drive()?.ejected() == open {
            return Ok(());
        }
        self.edit_drive(|drive| drive.set_ejected(open))
    }

    /// Select a populated slot or clear the open tray with `None`.
    pub fn select_disc(&mut self, index: Option<u32>) -> Result<(), CoreError> {
        let drive = self.drive()?;
        if !drive.ejected() || index.is_some_and(|i| i >= drive.count() || drive.image(i).is_none())
        {
            return Err("open tray and valid disc selection required".into());
        }
        if drive.selected() == index {
            return Ok(());
        }
        self.edit_drive(|drive| drive.select(index))
    }

    /// Whether the active drive supports playlist edits, independent of tray state.
    pub fn supports_disc_edits(&mut self) -> bool {
        E::DISC_CONTROL == DiscControl::Editable && self.disc_drive().is_some()
    }

    fn editable_drive(&mut self) -> Result<&dyn DiscDrive, CoreError> {
        if E::DISC_CONTROL != DiscControl::Editable {
            return Err("fixed playlist".into());
        }
        self.drive()
    }

    /// Reserve an empty playlist slot and return its index.
    pub fn add_disc(&mut self) -> Result<u32, CoreError> {
        let index = self.editable_drive()?.count();
        if index == u32::MAX {
            return Err("playlist full".into());
        }
        self.edit_drive(|drive| drive.add())?;
        Ok(index)
    }

    fn check_slot(&mut self, index: u32) -> Result<(), CoreError> {
        let drive = self.editable_drive()?;
        if !drive.ejected() || index >= drive.count() {
            return Err("open tray and valid playlist slot required".into());
        }
        Ok(())
    }

    pub fn remove_disc(&mut self, index: u32) -> Result<(), CoreError> {
        self.check_slot(index)?;
        self.edit_drive(|drive| drive.remove(index))
    }

    /// Replace or populate a slot. For byte loads `path` is optional metadata.
    pub fn replace_disc(
        &mut self,
        index: u32,
        data: &[u8],
        path: Option<&str>,
    ) -> Result<(), CoreError> {
        self.check_slot(index)?;
        if E::NEED_FULLPATH {
            return Err("expected file-backed disc".into());
        }
        self.edit_drive(|drive| drive.replace(index, DiscContent::Bytes { data, path }))
    }

    pub fn replace_disc_path(
        &mut self,
        index: u32,
        path: impl AsRef<Path>,
    ) -> Result<(), CoreError> {
        self.check_slot(index)?;
        if !E::NEED_FULLPATH {
            return Err("expected disc bytes".into());
        }
        let image = PathContent::open(path.as_ref(), E::INFO.extensions)?;
        self.edit_drive(|drive| drive.replace(index, DiscContent::File(image)))
    }
}
