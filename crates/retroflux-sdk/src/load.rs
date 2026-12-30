use std::path::Path;

use crate::firmware::Firmware;
use crate::{Content, CoreError, Emulator, PathContent, SubsystemInput};

/// What a host wants to boot. Copying a load shares only its inputs, never a
/// running machine. Each use revalidates the configuration and reopens files.
/// Keep the backing files stable across runs when comparing machines.
#[derive(Clone, Copy)]
#[must_use]
pub struct Load<'a> {
    source: Source<'a>,
    choices: &'a [(&'a str, &'a str)],
    files: &'a [(&'a str, &'a [u8])],
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Content(Content<'a>),
    Path(&'a Path),
    Subsystem(u32, &'a [SubsystemInput<'a>]),
}

impl<'a> From<Content<'a>> for Load<'a> {
    fn from(content: Content<'a>) -> Self {
        Self::content(content)
    }
}

impl<'a> Load<'a> {
    const fn new(source: Source<'a>) -> Self {
        Self {
            source,
            choices: &[],
            files: &[],
        }
    }

    /// Borrow bytes, including an empty image, or request a no-content boot.
    pub const fn content(content: Content<'a>) -> Self {
        Self::new(Source::Content(content))
    }

    /// Request an open, nonempty regular file by absolute path, not a byte copy.
    pub fn path(path: &'a Path) -> Self {
        Self::new(Source::Path(path))
    }

    /// Supply all declared slots in order, including explicit missing slots.
    pub const fn subsystem(id: u32, inputs: &'a [SubsystemInput<'a>]) -> Self {
        Self::new(Source::Subsystem(id, inputs))
    }

    pub fn is_subsystem(&self) -> bool {
        matches!(self.source, Source::Subsystem(..))
    }

    /// Replace startup overrides. Unknown or duplicate keys and undeclared
    /// values are rejected before construction. Omitted keys use defaults.
    pub const fn options(mut self, choices: &'a [(&'a str, &'a str)]) -> Self {
        self.choices = choices;
        self
    }

    /// Replace the borrowed firmware files, identified by exact filename.
    pub const fn firmware(mut self, files: &'a [(&'a str, &'a [u8])]) -> Self {
        self.files = files;
        self
    }

    /// Construct a bare machine for machine-level tests such as probing a
    /// decoder. Validates inputs but does not create session storage or check
    /// output capabilities. For playback use [`crate::NativeSession::load`].
    pub fn build<E: Emulator>(self) -> Result<E, CoreError> {
        self.mount().map(|(machine, _)| machine)
    }

    // Keep the active region IDs alongside the result: the core takes ownership
    // of the prepared slots, and missing slots must never allocate storage.
    pub(crate) fn mount<E: Emulator>(self) -> Result<(E, Vec<u32>), CoreError> {
        crate::validate_declarations::<E>()?;
        let options = crate::options::resolve::<E>(self.choices)?;
        // Explain an incompatible source before a missing BIOS obscures it.
        // Still validate firmware before opening any content files.
        let compatible = match self.source {
            Source::Content(Content::None) => E::INFO.supports_no_content,
            Source::Content(Content::Bytes(_)) => !E::NEED_FULLPATH,
            Source::Path(_) => E::NEED_FULLPATH,
            Source::Subsystem(..) => true,
        };
        if !compatible {
            return Err(content_error::<E>());
        }
        let firmware = Firmware::validate(E::FIRMWARE, self.files)?;
        let config = LoadConfig {
            options: &options,
            firmware,
        };
        let content = match self.source {
            Source::Content(Content::None) => LoadContent::None,
            Source::Content(Content::Bytes(bytes)) => LoadContent::Bytes(bytes),
            Source::Path(path) => LoadContent::Path(PathContent::open(path, E::INFO.extensions)?),
            Source::Subsystem(id, inputs) => {
                let mode = E::SUBSYSTEMS
                    .iter()
                    .find(|mode| mode.id == id)
                    .ok_or("unknown subsystem")?;
                let machine = E::load_subsystem(id, mode.prepare(inputs)?, config)?;
                let regions = mode
                    .slots
                    .iter()
                    .zip(inputs)
                    .filter(|(_, input)| !matches!(input, SubsystemInput::Missing))
                    .flat_map(|(slot, _)| slot.memory.iter().map(|region| region.id))
                    .collect();
                return Ok((machine, regions));
            }
        };
        Ok((E::load(content, config)?, Vec::new()))
    }
}

fn content_error<E: Emulator>() -> CoreError {
    let mode = if E::NEED_FULLPATH {
        "full-path content"
    } else {
        "content bytes"
    };
    let mut message = format!("{} requires {mode}", E::INFO.name);
    if !E::INFO.extensions.is_empty() {
        message.push_str(&format!(" (.{})", E::INFO.extensions.join(", .")));
    }
    for file in E::FIRMWARE.iter().filter(|file| file.required) {
        let size = if file.size.is_multiple_of(1024) {
            format!("{} KiB", file.size / 1024)
        } else {
            format!("{} bytes", file.size)
        };
        let limit = if file.archive { "up to " } else { "" };
        message.push_str(&format!("; supply {} ({limit}{size})", file.name));
    }
    message.into()
}

/// Validated ordinary content delivered to [`Emulator::load`]. Only full-path
/// machines receive `Path`; either kind can opt in to `None`.
pub enum LoadContent<'a> {
    None,
    Bytes(&'a [u8]),
    Path(PathContent),
}

/// Resolved startup inputs. The SDK never replays these choices after load.
pub struct LoadConfig<'a> {
    options: &'a [(&'static str, &'a str)],
    firmware: Firmware<'a>,
}

impl<'a> LoadConfig<'a> {
    /// Selected value (including the default), or `None` for an undeclared key.
    pub fn option(&self, key: &str) -> Option<&'a str> {
        self.options
            .iter()
            .find(|(name, _)| *name == key)
            .map(|&(_, value)| value)
    }

    /// One choice per declaration in declaration order.
    pub fn options(&self) -> &'a [(&'static str, &'a str)] {
        self.options
    }

    /// Validated bytes by exact filename. Missing optional and undeclared
    /// files return `None`. Copy any bytes the machine needs after loading.
    pub fn firmware(&self, name: &str) -> Option<&'a [u8]> {
        self.firmware.get(name)
    }
}
