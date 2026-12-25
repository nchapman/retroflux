use super::{AutosaveError, Host, PendingSave, SaveFile, SaveRam};

/// A fixed-size battery image backed by a potentially variable RAM region.
/// Restore the file before selecting a layout. Use `From<SaveFile>` for fixed RAM.
pub struct BatteryRam {
    file: SaveFile,
    layout: Layout,
}

enum Layout {
    Fixed,
    Trimmed(u8),
    Prefix { image: Vec<u8>, sizes: Vec<usize> },
}

impl From<SaveFile> for BatteryRam {
    fn from(file: SaveFile) -> Self {
        Self {
            file,
            layout: Layout::Fixed,
        }
    }
}

impl BatteryRam {
    /// The exposed region omits trailing erased bytes. A fully erased region
    /// only needs publishing when replacing an earlier snapshot.
    pub fn trimmed(file: SaveFile, erased: u8) -> Self {
        Self {
            file,
            layout: Layout::Trimmed(erased),
        }
    }

    /// Read the initial full image before the region shrinks. Update only the
    /// visible prefix for the supplied sizes, skipping absent regions entirely.
    pub fn prefix<S: SaveRam>(
        file: SaveFile,
        sizes: &[usize],
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<Self, S::Error> {
        let image = file.snapshot(|bytes| session.read_save_ram(host, bytes))?;
        Ok(Self {
            file,
            layout: Layout::Prefix {
                image,
                sizes: sizes.to_vec(),
            },
        })
    }

    pub fn file(&self) -> &SaveFile {
        &self.file
    }

    /// Copy the visible RAM on the core thread, preserving any hidden suffix.
    pub fn stage<S: SaveRam>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), S::Error> {
        self.file.staged = None;
        self.file.staged = self.snapshot(session, host)?;
        Ok(())
    }

    /// Publish a staged image without losing the layout or the save lock.
    pub fn publish_staged(&mut self) -> std::io::Result<()> {
        self.file.publish_staged()
    }

    /// Checkpoint between steps, retaining the lock and the latest full image.
    pub fn autosave<S: SaveRam>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<(), AutosaveError<S::Error>> {
        self.stage(session, host).map_err(AutosaveError::Capture)?;
        self.publish_staged().map_err(AutosaveError::Publish)
    }

    /// Capture for publication after teardown, or skip an absent region.
    pub fn capture<S: SaveRam>(
        mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<Option<PendingSave>, S::Error> {
        Ok(self.snapshot(session, host)?.map(|bytes| PendingSave {
            file: self.file,
            bytes,
        }))
    }

    fn snapshot<S: SaveRam>(
        &mut self,
        session: &mut S,
        host: &mut Host<'_>,
    ) -> Result<Option<Vec<u8>>, S::Error> {
        match &mut self.layout {
            Layout::Fixed => {}
            Layout::Trimmed(erased) => {
                let size = session.save_ram_size(host)?;
                if size == 0 && !self.file.has_snapshot() {
                    return Ok(None);
                }
                if size <= self.file.size {
                    let mut bytes = vec![*erased; self.file.size];
                    session.read_save_ram(host, &mut bytes[..size])?;
                    return Ok(Some(bytes));
                }
            }
            Layout::Prefix { image, sizes } => {
                let size = session.save_ram_size(host)?;
                if size == 0 {
                    return Ok(None);
                }
                if size == image.len() || (size < image.len() && sizes.contains(&size)) {
                    session.read_save_ram(host, &mut image[..size])?;
                    return Ok(Some(image.clone()));
                }
            }
        }
        // Require an exact full-image transfer for fixed or unexpected sizes.
        self.file
            .snapshot(|bytes| session.read_save_ram(host, bytes))
            .map(Some)
    }
}
