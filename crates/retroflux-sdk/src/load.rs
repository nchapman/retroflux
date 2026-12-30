use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::firmware::Firmware;
use crate::{Content, CoreError, Emulator, PathContent, SubsystemInput};

/// Signed nanoseconds relative to 1970-01-01 00:00:00 UTC, ignoring leap seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixNanos(pub i128);

/// Reading the clock never advances emulated time.
pub trait WallClock {
    fn now(&self) -> UnixNanos;
}

#[derive(Clone, Copy, Debug)]
pub struct FixedClock(pub UnixNanos);

impl WallClock for FixedClock {
    fn now(&self) -> UnixNanos {
        self.0
    }
}

/// External clock shared by a load and its sessions. The default reads system
/// time only when requested. Not guest state: reset and restore do not rewind it.
#[derive(Clone, Default)]
pub struct SessionClock(Option<Arc<dyn WallClock + Send + Sync>>);

impl SessionClock {
    pub fn new(source: impl WallClock + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(source)))
    }

    /// Read once, rejecting pre-epoch times and out-of-range timestamps.
    pub fn unix_seconds(&self) -> Result<u64, CoreError> {
        Ok(self.now().0.div_euclid(1_000_000_000).try_into()?)
    }
}

impl WallClock for SessionClock {
    fn now(&self) -> UnixNanos {
        if let Some(source) = &self.0 {
            return source.now();
        }
        // Duration's u64 seconds always fit in i128 nanoseconds.
        UnixNanos(match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        })
    }
}

/// What a host wants to boot. Copying a load shares only its inputs, never a
/// running machine. Each use revalidates the configuration and reopens files.
/// Keep the backing files stable across runs when comparing machines.
#[derive(Clone, Copy)]
#[must_use]
pub struct Load<'a> {
    source: Source<'a>,
    pub(crate) clock: &'a SessionClock,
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

pub(crate) struct Mounted<E> {
    pub emulator: E,
    pub regions: Vec<u32>,
    pub options: Vec<(&'static str, &'static str)>,
}

impl<'a> Load<'a> {
    const fn new(source: Source<'a>) -> Self {
        Self {
            source,
            clock: &SessionClock(None),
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

    /// Share an external clock with the machine at construction and during
    /// execution. Leave unset for system time. The session retains the source.
    pub const fn clock(mut self, clock: &'a SessionClock) -> Self {
        self.clock = clock;
        self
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
        self.mount().map(|mounted| mounted.emulator)
    }

    // Keep the active region IDs alongside the result: the core takes ownership
    // of the prepared slots, and missing slots must never allocate storage.
    pub(crate) fn mount<E: Emulator>(self) -> Result<Mounted<E>, CoreError> {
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
            clock: self.clock,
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
                return Ok(Mounted {
                    emulator: machine,
                    regions,
                    options,
                });
            }
        };
        Ok(Mounted {
            emulator: E::load(content, config)?,
            regions: Vec::new(),
            options,
        })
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
    clock: &'a SessionClock,
}

impl<'a> LoadConfig<'a> {
    /// Same external source as [`crate::FrameContext::clock`].
    pub fn clock(&self) -> &SessionClock {
        self.clock
    }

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
