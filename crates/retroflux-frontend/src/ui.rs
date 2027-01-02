//! Host presentation and shared menu typography.
mod graphics;
#[cfg(any(feature = "software", test))]
pub mod software;
#[cfg(feature = "display")]
pub use graphics::WgpuDisplay;
pub use graphics::{Presentation, PresentedScene};
pub use retroflux_ui::clean::ui as new;

use crate::power::Battery;
use retroflux_ui::clean::Header;
use std::time::{Duration, Instant};

/// Derive the label and its next change from the same wall-clock sample.
/// Use an absolute wake so unrelated events cannot postpone the repaint.
pub(crate) fn clock(next: &mut Option<Instant>) -> String {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let elapsed = Duration::new(now.second().into(), now.nanosecond());
    *next = Some(Instant::now() + Duration::from_secs(60).saturating_sub(elapsed));
    now.format("%H:%M").to_string()
}

pub(crate) fn status(battery: Option<Battery>, clock: &str) -> Header<'_> {
    Header {
        status: clock,
        battery: battery.map(|b| b.percent.min(100)),
        charging: battery.is_some_and(|b| b.charging),
        ..Header::default()
    }
}

pub(crate) fn toast_icon(text: &str) -> retroflux_ui::clean::Icon {
    use retroflux_ui::clean::Icon;
    if text.starts_with("Brightness: ") {
        return Icon::Display;
    }
    if text.starts_with("Speaker volume: ") {
        return Icon::Volume;
    }
    if [
        "State saved",
        "State loaded",
        "Saved",
        "Defaults restored",
        "Game reset",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
    {
        Icon::Check
    } else {
        Icon::Info
    }
}
