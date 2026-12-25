//! Exercise the packaged executable without touching an existing library.
//! QEMU uses the same code except for the native display and audio device.
use std::time::{Duration, Instant};

use retroflux_core::Geometry;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Application, Event, Launch, Presentation};
use retroflux_input::Button;
use retroflux_libretro::HardwareApi;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

use crate::renderer::{self, Panel, Renderer};
use crate::{Storage, host};

pub fn run(window: bool) -> AppResult<()> {
    let sdl = sdl2::init()?;
    let temp = tempfile::tempdir()?;
    let storage = Storage::local(crate::Device::Brick, temp.path())?;
    let mut app = storage.application([])?;
    if !window {
        return exercise(
            &sdl,
            &storage,
            app,
            &mut Headless,
            5,
            HardwareApi::Auto,
            |_| true,
        );
    }
    match renderer::open(storage.device, false, &mut app)? {
        Renderer::Gles(mut screen) => {
            let api = screen.hardware_api()?;
            exercise(
                &sdl,
                &storage,
                app,
                screen.as_mut(),
                180,
                api,
                crate::display::Screen::showing_shared_frame,
            )
        }
        Renderer::Vulkan(mut screen) => {
            let api = screen.hardware_api()?;
            exercise(&sdl, &storage, app, screen.as_mut(), 180, api, |screen| {
                screen.showing_video()
            })
        }
    }
}

fn exercise<P: Presentation>(
    sdl: &sdl2::Sdl,
    storage: &Storage,
    mut app: Application<Game>,
    surface: &mut P,
    count: u64,
    api: HardwareApi,
    check_frame: impl Fn(&P) -> bool,
) -> AppResult<()> {
    let events = sdl.event()?;
    let wakes = host::Wakes::default();
    let mut pump = sdl.event_pump()?;
    let end = Instant::now() + Duration::from_secs(30);
    let launch = fixture_launch(&mut app, surface, storage.device.size(), end, || {
        pump.wait_event_timeout(10);
    })?;
    let core = retroflux_handheld::select_core(storage, &launch, None)?;
    app.start(Ok(host::start(
        storage,
        launch,
        core,
        api,
        wakes.sender(&events),
    )?));
    app.game().unwrap().set_active(true);
    let mut sequence = 0;
    let mut presented = 0;
    let start = Instant::now();
    while sequence < count || app.game().unwrap().transitioning() {
        if Instant::now() >= end {
            return Err("Pulse playback timed out".into());
        }
        if app.game().unwrap().finished() {
            app.close()?;
            return Err("Pulse stopped early".into());
        }
        if let Some(event) = pump.wait_event_timeout(100)
            && wakes.received(&event)
            && let Some(frame) = app.draw(surface, storage.device.size(), || {})?.presented
            && frame.sequence > sequence
        {
            if !check_frame(surface) {
                return Err("Pulse fell back to a software upload".into());
            }
            sequence = frame.sequence;
            presented += 1;
        }
    }
    eprintln!(
        "Pulse: {presented} distinct presentations / {sequence} publications in {:.3}s",
        start.elapsed().as_secs_f64()
    );
    app.input(Event::Back);
    app.draw(surface, storage.device.size(), || {})?;
    if !check_frame(surface) {
        return Err("Pause lost the Pulse frame".into());
    }
    retroflux_handheld::verify_state(app.game().unwrap(), end, || {
        if let Some(event) = pump.wait_event_timeout(50) {
            wakes.received(&event);
        }
    })?;
    app.close()?;
    app.draw(surface, storage.device.size(), || {})?;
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
        if app.playable() {
            return app
                .input(Event::Button(Button::A, false))
                .ok_or_else(|| "Cannot open fixture".into());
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
    fn set_scanlines(&mut self, _: bool) -> AppResult<()> {
        Ok(())
    }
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
