use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Application, Presentation};

use crate::{Device, display, vulkan};

pub trait Panel: Presentation {
    fn refresh_millihertz(&self) -> Option<u32>;
    fn window_id(&self) -> Option<u32>;
}

pub enum Renderer {
    Vulkan(Box<vulkan::Screen>),
    Gles(Box<display::Screen>),
}

pub fn open(device: Device, fullscreen: bool, app: &mut Application<Game>) -> AppResult<Renderer> {
    // Set before the first SDL video subsystem, even if Vulkan tries it first.
    display::egl_hints();
    let preference = std::env::var("RETROFLUX_RENDERER").ok();
    open_preferred(device, fullscreen, app, preference.as_deref())
}

pub fn open_preferred(
    device: Device,
    fullscreen: bool,
    app: &mut Application<Game>,
    preference: Option<&str>,
) -> AppResult<Renderer> {
    select(
        preference,
        || vulkan::open(device, fullscreen, app).map(|screen| Renderer::Vulkan(Box::new(screen))),
        || display::Screen::new(device, fullscreen).map(|screen| Renderer::Gles(Box::new(screen))),
    )
}

fn select<T>(
    preference: Option<&str>,
    vulkan: impl FnOnce() -> AppResult<T>,
    gles: impl FnOnce() -> AppResult<T>,
) -> AppResult<T> {
    fn attempt<T>(
        first: &str,
        start: impl FnOnce() -> AppResult<T>,
        next: &str,
        fallback: impl FnOnce() -> AppResult<T>,
    ) -> AppResult<T> {
        start().or_else(|error| {
            eprintln!("Retroflux: {first} unavailable ({error}); trying {next}");
            fallback().map_err(|other| format!("{first}: {error}; {next}: {other}").into())
        })
    }
    match preference {
        Some("gles") => attempt("GLES", gles, "Vulkan", vulkan),
        other => {
            if let Some(value) = other
                && !matches!(value, "auto" | "vulkan")
            {
                eprintln!("Ignoring RETROFLUX_RENDERER={value:?}; expected auto, vulkan or gles");
            }
            attempt("Vulkan", vulkan, "GLES", gles)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_preference_can_fall_back_but_success_stops_probing() {
        for value in [None, Some("auto"), Some("vulkan"), Some("other")] {
            assert_eq!(select(value, || Ok(1), || panic!()).unwrap(), 1);
            for reason in ["missing loader", "no hardware", "first present failed"] {
                assert_eq!(select(value, || Err(reason.into()), || Ok(2)).unwrap(), 2);
            }
        }
        assert_eq!(select(Some("gles"), || panic!(), || Ok(2)).unwrap(), 2);
        assert_eq!(
            select(Some("gles"), || Ok(1), || Err("EGL".into())).unwrap(),
            1
        );
        let err =
            select::<()>(None, || Err("no surface".into()), || Err("EGL".into())).unwrap_err();
        assert!(err.to_string().contains("no surface") && err.to_string().contains("EGL"));
    }
}
