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
pub use application::{Activity, Application, Backend, Event, Launch, WakeSources};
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
    Rg40xxV,
    MiyooMini,
}

/// Presentation and input facts. Menu behavior consumes these without
/// knowing which host supplied them.
#[derive(Clone, Copy)]
pub(crate) struct Capabilities {
    pub rgb565_only: bool,
    pub menu_hint: &'static str,
}

impl Platform {
    pub(crate) fn capabilities(self) -> Capabilities {
        Capabilities {
            rgb565_only: self == Self::MiyooMini,
            menu_hint: match self {
                Self::Desktop => "Both stick clicks and F1 always work.",
                Self::Android => "Both stick clicks and Android Back always work.",
                Self::TrimuiBrick | Self::Rg40xxV | Self::MiyooMini => {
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
    Save,
    Load,
    Slot(bool),
    Preview,
    ToggleFast,
    HoldFast(bool),
    Mute,
}

#[derive(Clone, Default)]
pub struct Status {
    pub settings: Option<std::sync::Arc<settings::Snapshot>>,
    pub slot: preview::Slot,
    pub loaded: bool,
    pub indicator: Option<&'static str>,
    pub message: String,
}

pub struct Library {
    pub root: PathBuf,
    pub options: ListingOptions,
}
