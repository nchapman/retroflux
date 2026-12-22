//! Host presentation and shared menu typography.
mod graphics;
pub use graphics::Presentation;
#[cfg(feature = "gpu")]
pub use graphics::WgpuDisplay;
pub use retroflux_ui::clean::ui as new;

pub(crate) fn toast_icon(text: &str) -> retroflux_ui::clean::Icon {
    use retroflux_ui::clean::Icon;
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
