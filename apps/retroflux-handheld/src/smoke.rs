//! Exercise the packaged executable without touching an existing library.
//! QEMU uses the same code except for the native display and audio device.
use std::time::{Duration, Instant};

use retroflux_core::Geometry;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Application, Event, Launch, Presentation, Request};
use retroflux_input::Button;
use retroflux_libretro::HardwareApi;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

use crate::drivers::{self, Screens};
use crate::renderer::Renderer;
use crate::{Profile, Storage, host};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Headless,
    Hardware,
    Offscreen,
    Software,
}

fn check_frame(screens: &Screens, mode: &Mode) -> AppResult<()> {
    if let Some(Renderer::Vulkan(panel)) = &screens.panel
        && !panel.showing_video()
    {
        return Err("Vulkan lost the Pulse frame".into());
    }
    if *mode == Mode::Offscreen
        && !matches!(&screens.panel, Some(Renderer::Gles(p)) if p.showing_uploaded_frame())
    {
        return Err("Missing offscreen GLES upload".into());
    }
    let shared = matches!(&screens.panel, Some(Renderer::Gles(p)) if p.showing_shared_frame());
    if shared != (*mode == Mode::Hardware) {
        return Err("Pulse used the wrong frame transport".into());
    }
    Ok(())
}

pub fn run(
    mode: Mode,
    fullscreen: Option<Profile>,
    session: Option<crate::session::Reader>,
) -> AppResult<()> {
    let window = mode != Mode::Headless;
    let sdl = sdl2::init()?;
    let temp = tempfile::tempdir()?;
    let is_fullscreen = fullscreen.is_some();
    let storage = Storage::local(fullscreen.unwrap_or(Profile::Brick), temp.path())?;
    let display = storage.device.display();
    let mut library = storage.application([])?;
    if let Some(reader) = session {
        library.set_battery_reader(move || reader.battery());
    }
    let mut screens = window
        .then(|| Screens::open(display, is_fullscreen, &mut library))
        .transpose()?;
    if let Some(screens) = &mut screens
        && mode == Mode::Offscreen
    {
        screens.gles_output = |_| Err("probe: no EGL share group".into());
    }
    // Drop pending replies before joining the worker, then release the panel.
    let mut app = library;
    let count = if window { 180 } else { 5 };
    let events = sdl.event()?;
    let wakes = host::Wakes::default();
    let mut pump = sdl.event_pump()?;
    let end = Instant::now() + Duration::from_secs(30);
    let size = display.size();
    let wait = || {
        pump.wait_event_timeout(10);
    };
    let launch = match screens.as_mut().and_then(|s| s.panel.as_mut()) {
        Some(Renderer::Gles(p)) => fixture_launch(&mut app, p.as_mut(), size, end, wait)?,
        Some(Renderer::Vulkan(p)) => fixture_launch(&mut app, p.as_mut(), size, end, wait)?,
        None => fixture_launch(&mut app, &mut Headless, size, end, wait)?,
    };
    let plan = retroflux_handheld::launch_plan(&storage, launch, None)?;
    let initial_vulkan = screens.as_ref().is_some_and(|s| s.library_vulkan.get());
    let mut pending = if screens.is_some() {
        let (game, pending) = drivers::start(plan, initial_vulkan, wakes.sender(&events))?;
        app.start(Ok(game));
        Some(pending)
    } else {
        app.start(Ok(host::start(
            plan,
            HardwareApi::Auto,
            wakes.sender(&events),
        )?));
        None
    };
    app.game().unwrap().set_active(true);
    let mut sequence = 0;
    let mut presented = 0;
    let start = Instant::now();
    while presented < count || app.game().unwrap().transitioning() {
        if Instant::now() >= end {
            return Err("Pulse playback timed out".into());
        }
        if app.game().unwrap().finished() {
            app.close()?;
            return Err("Pulse stopped early".into());
        }
        if let Some(event) = pump.wait_event_timeout(10) {
            wakes.received(&event);
        }
        let draw = if let (Some(screens), Some(pending)) = (&mut screens, &mut pending) {
            if !screens.service(pending, &mut app)? {
                continue;
            }
            if pending.display.uses_hardware() != matches!(mode, Mode::Hardware | Mode::Offscreen)
                || (mode == Mode::Offscreen && pending.display.active() != Some(false))
            {
                return Err("Unexpected Pulse hardware negotiation".into());
            }
            if pending.display.active() == Some(true) {
                presented = pending.display.game_draws() as u64;
                if presented > 0 && !app.game().unwrap().transitioning() && sequence > 0 {
                    continue;
                }
            }
            let draw = screens.draw(Some(pending), &mut app, || {})?;
            if pending.display.active() == Some(true) {
                sequence = presented;
            } else if draw.presented.is_some() {
                check_frame(screens, &mode)?;
            }
            draw
        } else {
            app.draw(&mut Headless, size, || {})?
        };
        if let Some(frame) = draw.presented
            && frame.sequence > sequence
        {
            sequence = frame.sequence;
            presented += 1;
        }
    }
    eprintln!(
        "Pulse: {presented} game presentations in {:.3}s",
        start.elapsed().as_secs_f64()
    );
    app.input(Event::Back);
    if let (Some(screens), Some(pending)) = (&mut screens, &mut pending) {
        let redraws = pending.display.redraws();
        let mut swapped = false;
        let draw = screens.draw(Some(pending), &mut app, || swapped = true)?;
        if pending.display.active() == Some(true) {
            while pending.display.redraws() == redraws {
                if Instant::now() >= end {
                    return Err("Native pause was not presented".into());
                }
                if let Some(event) = pump.wait_event_timeout(10) {
                    wakes.received(&event);
                }
                screens.service(pending, &mut app)?;
                if pending.display.redraws() == redraws {
                    screens.draw(Some(pending), &mut app, || {})?;
                }
            }
        } else {
            if draw.retry || !swapped {
                return Err("Pause lost the Pulse frame".into());
            }
            check_frame(screens, &mode)?;
        }
    } else {
        app.draw(&mut Headless, size, || {})?;
    }
    retroflux_handheld::verify_state(app.game().unwrap(), end, || {
        if let (Some(screens), Some(pending)) = (&mut screens, &mut pending) {
            screens.requests(pending, |_| unreachable!("negotiation finished"));
        }
        if let Some(event) = pump.wait_event_timeout(50) {
            wakes.received(&event);
        }
    })?;
    drop(pending);
    app.close()?;
    if let Some(screens) = &mut screens {
        screens.restore(&mut app)?;
        if matches!(screens.panel, Some(Renderer::Vulkan(_))) != initial_vulkan
            || screens.draw(None, &mut app, || {})?.retry
        {
            return Err("Library driver was not restored".into());
        }
        eprintln!("Retroflux: library driver restored");
    }
    println!(
        "Retroflux Handheld: SDL {}, Pulse, pause, save preview and load OK",
        sdl2::version::version()
    );
    Ok(())
}

pub(super) fn fixture_launch(
    app: &mut Application<Game>,
    surface: &mut impl Presentation,
    size: (u32, u32),
    end: Instant,
    mut wait: impl FnMut(),
) -> AppResult<Launch> {
    loop {
        if Instant::now() >= end {
            return Err("Fixture discovery timed out".into());
        }
        if app.update() {
            app.draw(surface, size, || {})?;
        }
        if retroflux_handheld::fixture_ready(app) {
            return match app.input(Event::Button(Button::A, false)) {
                Some(Request::Launch(launch)) => Ok(launch),
                _ => Err("Cannot open fixture".into()),
            };
        }
        wait();
    }
}

pub(super) struct Headless;
impl Presentation for Headless {
    fn game_transition(
        &self,
        _: retroflux_ui::clean::Transition,
    ) -> retroflux_ui::clean::Transition {
        // No overlay renderer. Verify the actual Pulse upload on every draw.
        retroflux_ui::clean::Transition::Instant
    }
    fn clear_frame(&mut self) {}
    fn set_scale(&mut self, _: Scale) {}

    fn draw_latest(
        &mut self,
        _: (u32, u32),
        frames: &mut FrameReceiver,
        present: impl FnOnce(),
    ) -> AppResult<bool> {
        let Some((video, _)) = frames.latest() else {
            return Ok(false);
        };
        let Some((w, h, rgba)) = video.take_upload()? else {
            return Ok(false);
        };
        if (w, h) != (16, 8)
            || rgba.len() != 16 * 8 * 4
            || rgba.as_chunks::<4>().0.iter().all(|p| p == &rgba[..4])
        {
            return Err("Invalid Pulse frame".into());
        }
        present();
        Ok(true)
    }
    fn draw_ui<M>(
        &mut self,
        _: (u32, u32),
        _: &mut Ui,
        _: &Frame<M>,
        _: Option<(&mut SoftwareVideo, Geometry)>,
        present: impl FnOnce(),
    ) -> AppResult<bool> {
        present();
        Ok(false)
    }
}
