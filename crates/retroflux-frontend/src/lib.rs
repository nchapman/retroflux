//! Retroflux application composition. Hosts translate OS events and own surfaces;
//! playback backends exchange commands and owned snapshots, never UI objects.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use retroflux_library::ListingOptions;

mod application;
mod cadence;
pub mod emulators;
pub mod environment;
#[cfg(feature = "playback")]
pub mod playback;
pub use application::{
    Activity, Application, Backend, DeviceKey, DeviceResponse, Event, Launch, Request, WakeSources,
};
mod game;
pub use game::{Control, Draw, GameScreen};
#[cfg(feature = "playback")]
pub mod keyboard;
pub mod menu;
pub mod pad;
pub mod pause;
mod power;
pub mod preview;
mod repeat;
mod setup;
pub use setup::Installation;
pub mod settings;
pub mod ui;
pub use ui::Presentation;
#[cfg(feature = "display")]
pub use ui::WgpuDisplay;

pub type AppResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Desktop,
    Android,
    TrimuiBrick,
    Handheld,
    MiyooMini,
}

/// Input facts for menus, independent of the host that supplied them.
#[derive(Clone, Copy)]
pub(crate) struct Capabilities {
    pub menu_hint: &'static str,
}

impl Platform {
    pub(crate) fn capabilities(self) -> Capabilities {
        Capabilities {
            menu_hint: match self {
                Self::Desktop => "Both stick clicks and F1 always work.",
                Self::Android => "Both stick clicks and Android Back always work.",
                Self::TrimuiBrick | Self::Handheld | Self::MiyooMini => {
                    "The Menu button always works."
                }
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Edit(settings::Edit),
    ChangeDisc(u32),
    EffectUnavailable,
    Quit,
    Advance,
    Reset,
    /// Echo the request ID in `Status::menu_reset` after a successful reset.
    ResetFromMenu(usize),
    Save,
    Load,
    /// Load and echo the request ID in `Status::menu_load`, even on refusal.
    LoadFromMenu(usize),
    /// Restore the overwritten save slot, or reverse that restoration.
    Undo,
    Slot(bool),
    /// Set an absolute slot and echo the request ID in `Status::menu_slot`.
    SelectSlot {
        number: u8,
        request: usize,
    },
    Preview,
    ToggleFast,
    HoldFast(bool),
    Mute,
}

#[cfg(feature = "playback")]
impl Command {
    fn is_reset(&self) -> bool {
        matches!(self, Self::Reset | Self::ResetFromMenu(_))
    }
}

/// Which state command can be undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    Save,
}

#[derive(Clone, Default)]
pub struct Status {
    pub settings: Option<std::sync::Arc<settings::Snapshot>>,
    pub slot: preview::Slot,
    pub undo: Option<Undo>,
    pub loaded: bool,
    /// Which menu load completed. `loaded` reports whether it succeeded.
    pub menu_load: Option<usize>,
    /// Completion of a menu selection, even when no preview is available.
    pub menu_slot: Option<usize>,
    /// Which menu reset succeeded. A failed reset ends the worker session.
    pub menu_reset: Option<usize>,
    pub indicator: Option<&'static str>,
    pub message: String,
}

pub struct Library {
    pub root: PathBuf,
    pub options: ListingOptions,
}
