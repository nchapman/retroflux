//! SDL 1.2 host for Miyoo Mini handhelds and windowed Linux development.
mod audio;
mod bench;
mod gfx;
mod input;
mod profile;
mod sdl;
mod smoke;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use input::Controls;
use profile::{Device, Display};
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Launch, ui::software::SoftwareDisplay};
use retroflux_handheld::{Session, Storage};

type Screen = SoftwareDisplay<sdl::Video>;

fn events(
    host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
    controls: &mut Controls,
    video: &mut sdl::Video,
    volume_keys: bool,
) -> bool {
    for _ in 0..128 {
        match video.poll() {
            None => break,
            Some(sdl::Event::Quit) => return false,
            Some(sdl::Event::Expose) => host.dirty = true,
            Some(sdl::Event::Focus(focused)) => {
                host.set_focused(focused);
                if !focused {
                    *controls = Controls::default();
                }
                host.dirty = true;
            }
            Some(sdl::Event::Key(key, down)) => {
                if host.focused()
                    && let Some(action) = controls.key(key, down, volume_keys, !host.app.playing())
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
    let mut screen = Screen::new(sdl::Video::open(device.display)?);
    let profile = device.display == Display::MiGfx
        && mode == Mode::Interactive
        && std::env::var("RETROFLUX_MIYOO_PROFILE")
            .or_else(|_| std::env::var("RETROFLUX_LAUNCH_LOG"))
            .as_deref()
            == Ok("1");
    if profile {
        screen.output.profile();
    }
    // SDL 1.2 has no timed event wait. Coalesce frame wakes without delaying
    // playback for a polling interval, and pump physical keys at least every 8 ms.
    let (notify, wakes) = mpsc::sync_channel(1);
    // Drop the application (and join the audio worker) before SDL on all paths.
    let mut app = storage.application([])?;
    let updates = notify.clone();
    app.set_waker(move || {
        let _ = updates.try_send(());
    });
    // The channel holds one wake, not a frame count. A merged library
    // completion must neither force a redraw nor hide a playback notice.
    let frame = Arc::new(AtomicBool::new(false));
    let resolver = retroflux_handheld::resolver(&storage, None)?;
    app.set_resolver(resolver.clone());
    if mode == Mode::Interactive {
        app.enable_library_metadata();
    }
    let mut host = Session::new(app, size, None, |launch| {
        let sender = notify.clone();
        let pending = frame.clone();
        resolver.plan(launch)?.prefer_rgb565().start_with_audio(
            move |path| {
                #[allow(unsafe_code)]
                // SAFETY: The trusted installation supplies only reusable cores.
                // This host joins each worker before reloading.
                unsafe { retroflux_libretro::LibretroCore::open_reusable(path) }
                    .map_err(|e| e.to_string())
            },
            move || {
                pending.store(true, Ordering::Release);
                let _ = sender.try_send(());
            },
            move |mode, volume| audio::open(mode, volume, device.audio_latency_ms),
        )
    });
    if mode == Mode::Smoke {
        return smoke::exercise(&mut host, &mut screen, &wakes, device);
    }
    let result = play(&mut host, &mut screen, &wakes, &frame, device, mode);
    host.app.shutdown(result)?;
    screen.output.finish(profile || mode == Mode::Bench)?;
    if mode == Mode::Bench {
        eprintln!("Miyoo benchmark complete");
    }
    Ok(())
}

fn play(
    host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
    screen: &mut Screen,
    wakes: &mpsc::Receiver<()>,
    frame: &AtomicBool,
    device: Device,
    mode: Mode,
) -> AppResult<()> {
    let mut controls = Controls::default();
    let mut trial = (mode == Mode::Bench).then(bench::Trial::new);
    loop {
        if let Some(trial) = &mut trial {
            if trial.complete(host, &mut screen.output)? {
                break;
            }
        } else if !events(host, &mut controls, &mut screen.output, device.volume_keys) {
            break;
        }
        let delay = host.update(screen)?;
        if wakes
            .recv_timeout(Duration::from_millis(delay.min(8).into()))
            .is_ok()
            && frame.swap(false, Ordering::AcqRel)
        {
            host.dirty |= host.app.playing();
        }
    }
    Ok(())
}

fn main() -> AppResult<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let flag = args.first().and_then(|s| s.to_str());
    let local = Device::local(matches!(flag, Some("--local-560p" | "--smoke-560p")));
    match (flag, args.len()) {
        (Some("--smoke" | "--smoke-560p" | "--smoke-onion"), 1) => {
            let temp = tempfile::tempdir()?;
            let device = if flag == Some("--smoke-onion") { Device::onion(None)? } else { local };
            run(Storage::local(device, temp.path())?, Mode::Smoke)
        }
        (Some("--local" | "--local-560p"), 2) => {
            run(Storage::local(local, Path::new(&args[1]))?, Mode::Interactive)
        }
        (Some(command @ ("--bench-onion" | "--onion")), 2) => {
            if std::env::var("DEVICE_ID").as_deref() != Ok("354") {
                return Err("Expected a Miyoo Mini Plus running Onion".into());
            }
            let request = std::env::var_os("RETROFLUX_MIYOO_VIDEO");
            let device = Device::onion(request.as_deref().map(|s| s.to_str().unwrap_or("")))?;
            if command == "--bench-onion" {
                return bench::run(device, Path::new(&args[1]));
            }
            run(Storage::local(device, Path::new(&args[1]))?, Mode::Interactive)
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
