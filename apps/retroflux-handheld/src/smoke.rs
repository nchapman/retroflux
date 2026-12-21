//! Exercise the packaged executable without touching an existing library.
//! QEMU uses the same code except for the native display and audio device.
use std::time::{Duration, Instant};

use retroflux_core::Geometry;
use retroflux_frontend::{
    AppResult, Backend, Command, Control, Event, Presentation, preview::Preview,
};
use retroflux_input::Button;
use retroflux_native::Game;
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Scale, SoftwareVideo};

use crate::display::Screen;
use crate::{Storage, host};

pub fn run(window: bool) -> AppResult<()> {
    if window {
        exercise(&mut Screen::new(crate::Device::Brick, false)?, 180)
    } else {
        exercise(&mut Headless, 5)
    }
}

fn exercise(surface: &mut impl Presentation, count: u64) -> AppResult<()> {
    let sdl = sdl2::init()?;
    let events = sdl.event()?;
    let wakes = host::Wakes::default();
    let mut pump = sdl.event_pump()?;
    let temp = tempfile::tempdir()?;
    let storage = Storage::local(temp.path())?;
    let mut app = storage.application(None)?;
    let end = Instant::now() + Duration::from_secs(30);
    while !app.playable() {
        if Instant::now() >= end {
            return Err("Pulse discovery timed out".into());
        }
        app.update();
        pump.wait_event_timeout(10);
    }
    app.draw(surface, storage.device.size(), || {})?;
    let launch = app
        .input(Event::Button(Button::A, false))
        .ok_or("Cannot open Pulse")?;
    app.start(Ok(Game::start(
        launch,
        &storage.saves,
        wakes.sender(&events),
    )?));
    app.game().unwrap().set_active(true);
    let mut sequence = 0;
    let mut presented = 0;
    let start = Instant::now();
    while sequence < count {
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
    let screen = app.game().unwrap().screen().ok_or("Missing game screen")?;
    if !screen.menu_open() {
        return Err("Pause failed".into());
    }
    screen.control.command(Command::Save);
    screen.control.command(Command::Load);
    let mut preview = false;
    loop {
        if Instant::now() >= end {
            return Err("Pulse state round trip timed out".into());
        }
        if let Some(status) = screen.control.status() {
            preview |= matches!(status.slot.preview, Preview::Image(..));
            if status.loaded && preview {
                break;
            }
            if status.message.contains("failed") {
                return Err(status.message.into());
            }
        } else if let Some(event) = pump.wait_event_timeout(50) {
            wakes.received(&event);
        }
    }
    app.close()?;
    app.draw(surface, storage.device.size(), || {})?;
    println!(
        "Retroflux Handheld: SDL {}, Pulse, pause, save preview and load OK",
        sdl2::version::version()
    );
    Ok(())
}

pub(super) struct Headless;
impl Presentation for Headless {
    fn clear_frame(&mut self) {}
    fn set_scale(&mut self, _: Scale) {}
    fn set_scanlines(&mut self, _: bool) -> AppResult<()> {
        Ok(())
    }
    fn set_notification(&mut self, _: Option<&str>) {}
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
