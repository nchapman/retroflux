//! Inspect a trusted native libretro core without initializing it or loading content.

use thiserror::Error;

#[allow(unsafe_code)]
mod loader;

pub use loader::LibretroCore;

/// An owned snapshot; no strings or slices borrow memory from the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub extensions: Vec<String>,
    pub need_fullpath: bool,
    pub block_extract: bool,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("could not resolve core path: {0}")]
    Path(#[source] std::io::Error),
    #[error("could not load native library: {0}")]
    Load(#[source] libloading::Error),
    #[error("a core is already loaded; start a new process to inspect another core")]
    AlreadyLoaded,
    #[error("missing required export {name}: {source}")]
    MissingExport {
        name: &'static str,
        source: libloading::Error,
    },
    #[error("required export {0} has a null address")]
    NullExport(&'static str),
    #[error("incompatible libretro API version {found} (expected {expected})")]
    IncompatibleApi { expected: u32, found: u32 },
    #[error("core did not supply {0}")]
    MissingMetadata(&'static str),
    #[error("core supplied invalid UTF-8 in {0}")]
    InvalidEncoding(&'static str),
}
