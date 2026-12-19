//! Launcher menu and shared rendering for Retroflux frontends.

use std::path::PathBuf;

use retroflux_library::ListingOptions;

pub mod menu;
mod power;
pub mod ui;

pub struct Library {
    pub root: PathBuf,
    pub options: ListingOptions,
}
