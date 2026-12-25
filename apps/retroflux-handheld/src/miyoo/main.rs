//! SDL 1.2 host for Miyoo Mini handhelds and windowed Linux development.
mod audio;
mod bench;
mod display;
mod gfx;
mod input;
mod scanout;
mod sdl;
mod smoke;

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use display::Screen;
use input::Controls;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Launch, Platform};
use retroflux_handheld::{Session, Storage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Device {
    lessui: bool,
    onion: bool,
    high_resolution: bool,
    plus: bool,
}

impl Device {
    fn lessui(model: &str) -> AppResult<Self> {
        let (high_resolution, plus) = match model {
            "miyoomini" => (false, false),
            "miyoomini560p" => (true, false),
            "miyoominiplus" => (false, true),
            "miyoominiplus560p" => (true, true),
            _ => return Err("Expected a Miyoo Mini or Mini Plus running LessUI".into()),
        };
        Ok(Self {
            lessui: true,
            onion: false,
            high_resolution,
            plus,
        })
    }

    fn size(self) -> (u32, u32) {
        if self.high_resolution {
            (752, 560)
        } else {
            (640, 480)
        }
    }
}

impl retroflux_handheld::Profile for Device {
    fn data_directory(self) -> &'static str {
        ".userdata/miyoomini/Retroflux"
    }
    fn platform(self) -> Platform {
        Platform::MiyooMini
    }
}

fn events(
    host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
    controls: &mut Controls,
    video: &mut sdl::Video,
    plus: bool,
) -> bool {
    for _ in 0..128 {
        match video.poll() {
            None => break,
            Some(sdl::Event::Quit) => return false,
            Some(sdl::Event::Expose) => host.dirty = true,
            Some(sdl::Event::Focus(focused)) => {
                host.focused = focused;
                if !focused {
                    *controls = Controls::default();
                    host.reset();
                }
                host.dirty = true;
            }
            Some(sdl::Event::Key(key, down)) => {
                if host.focused
                    && let Some(action) = controls.key(key, down, plus, !host.app.playing())
                    && !host.handle(action)
                {
                    return false;
                }
            }
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Interactive,
    Smoke,
    Bench,
}

fn run(storage: Storage<Device>, mode: Mode) -> AppResult<()> {
    let device = storage.device;
    let size = device.size();
    let native = if device.onion && mode != Mode::Smoke {
        match std::env::var("RETROFLUX_MIYOO_VIDEO").as_deref() {
            Ok("gfx") => true,
            Ok("sdl") | Err(std::env::VarError::NotPresent) => false,
            _ => return Err("Expected RETROFLUX_MIYOO_VIDEO=gfx or sdl".into()),
        }
    } else {
        false
    };
    let mut screen = Screen::new(device, native)?;
    let profile = native
        && mode == Mode::Interactive
        && std::env::var("RETROFLUX_MIYOO_PROFILE")
            .or_else(|_| std::env::var("RETROFLUX_LAUNCH_LOG"))
            .as_deref()
            == Ok("1");
    if profile {
        screen.video.profile();
    }
    // SDL 1.2 has no timed event wait. Coalesce frame wakes without delaying
    // playback for a polling interval, and pump physical keys at least every 8 ms.
    let (notify, wakes) = mpsc::sync_channel(1);
    // Drop the application (and join the audio worker) before SDL on all paths.
    let mut host = Session::new(storage.application([])?, size, None, |launch| {
        let sender = notify.clone();
        let core = retroflux_handheld::select_core(&storage, &launch, None)?;
        Game::start_libretro_with_audio(
            launch,
            retroflux_frontend::playback::Resources::from(&core),
            move || {
                core.open_with(|path| {
                    #[allow(unsafe_code)]
                    // SAFETY: The trusted installation supplies only reusable cores.
                    // This host joins each worker before reloading.
                    unsafe { retroflux_libretro::LibretroCore::open_reusable(path) }
                        .map_err(|e| e.to_string())
                })
            },
            move || {
                let _ = sender.try_send(());
            },
            move |mode, volume| audio::open(mode, volume, device),
        )
    });
    if mode == Mode::Smoke {
        return smoke::exercise(&mut host, &mut screen, &wakes, device);
    }
    let result = play(&mut host, &mut screen, &wakes, device, mode);
    let closed = host.app.close();
    result?;
    closed?;
    screen.video.finish(profile || mode == Mode::Bench)?;
    if mode == Mode::Bench {
        eprintln!("Miyoo benchmark complete");
    }
    Ok(())
}

fn play(
    host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
    screen: &mut Screen,
    wakes: &mpsc::Receiver<()>,
    device: Device,
    mode: Mode,
) -> AppResult<()> {
    let mut controls = Controls::default();
    let mut trial = (mode == Mode::Bench).then(bench::Trial::new);
    loop {
        if let Some(trial) = &mut trial {
            if trial.complete(host, &mut screen.video)? {
                break;
            }
        } else if !events(host, &mut controls, &mut screen.video, device.plus) {
            break;
        }
        let delay = host.update(screen)?;
        if wakes
            .recv_timeout(Duration::from_millis(delay.min(8).into()))
            .is_ok()
        {
            host.dirty |= host.app.playing();
        }
    }
    Ok(())
}

fn main() -> AppResult<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let flag = args.first().and_then(|s| s.to_str());
    let onion = matches!(flag, Some("--onion" | "--smoke-onion" | "--bench-onion"));
    let local = Device {
        lessui: false,
        onion,
        high_resolution: matches!(flag, Some("--local-560p" | "--smoke-560p")),
        plus: onion,
    };
    match (flag, args.len()) {
        (Some("--smoke" | "--smoke-560p" | "--smoke-onion"), 1) => {
            let temp = tempfile::tempdir()?;
            run(Storage::local(local, temp.path())?, Mode::Smoke)
        }
        (Some("--local" | "--local-560p"), 2) => {
            run(Storage::local(local, Path::new(&args[1]))?, Mode::Interactive)
        }
        (Some(command @ ("--bench-onion" | "--onion")), 2) => {
            if std::env::var("DEVICE_ID").as_deref() != Ok("354") {
                return Err("Expected a Miyoo Mini Plus running Onion".into());
            }
            if command == "--bench-onion" {
                return bench::run(local, Path::new(&args[1]));
            }
            run(Storage::local(local, Path::new(&args[1]))?, Mode::Interactive)
        }
        (Some("--lessui"), 1) => {
            let device = Device::lessui(&std::env::var("LESSUI_DEVICE")?)?;
            run(retroflux_handheld::lessui(device)?, Mode::Interactive)
        }
        _ => Err(
            "Usage: retroflux-miyoo --local[-560p] SD_DIRECTORY | --onion DEV_DIRECTORY | --bench-onion ROM | --lessui | --smoke[-560p|-onion]".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_and_button_layout_are_independent() {
        for (name, size, plus) in [
            ("miyoomini", (640, 480), false),
            ("miyoominiplus", (640, 480), true),
            ("miyoomini560p", (752, 560), false),
            ("miyoominiplus560p", (752, 560), true),
        ] {
            let device = Device::lessui(name).unwrap();
            assert_eq!((device.size(), device.plus), (size, plus));
        }
        assert!(Device::lessui("brick").is_err());
        assert!(Device::lessui("miyoominiflip").is_err());
    }
}
