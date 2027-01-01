//! Driver-independent fixtures plus a live, temporary Pulse session. Never
//! compare all live frames: the worker can publish while the host is drawing.
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use retroflux_core::{Geometry, PixelFormat, VideoFrame, VideoSink};
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Application, Launch, Platform, Presentation, menu, pause};

use super::{Controls, Screen, Session, audio, events, input};

fn fixtures(screen: &mut Screen, device: super::Device) -> AppResult<()> {
    let size = device.size();
    let mut output = std::env::var_os("RETROFLUX_CAPTURE")
        .map(|path| File::create_new(std::path::PathBuf::from(path)))
        .transpose()?;
    let mut capture = |screen: &Screen| -> AppResult<()> {
        let pixels = screen.capture.as_deref().ok_or("capture unavailable")?;
        if pixels.len() != (size.0 * size.1) as usize || pixels.iter().all(|&p| p == pixels[0]) {
            return Err("Invalid smoke fixture".into());
        }
        if let Some(file) = &mut output {
            file.write_all(bytemuck::cast_slice(pixels))?;
        }
        Ok(())
    };
    // No asynchronous library scan or host battery reading in the comparison.
    let mut app = Application::<Game>::new(Platform::MiyooMini, menu::Menu::new(None, true));
    app.draw(screen, size, || {})?;
    capture(screen)?;
    let (mut sender, mut frames) = retroflux_video::frame_channel();
    sender.submit_frame(VideoFrame {
        data: bytemuck::cast_slice(&[0xf800u16, 0x07e0, 0x001f, 0xffff]),
        width: 2,
        height: 2,
        pitch: 4,
        format: PixelFormat::Rgb565,
    });
    sender.publish(Geometry {
        width: 2,
        height: 2,
        aspect_ratio: None,
    })?;
    if !screen.draw_latest(size, &mut frames, || {})? {
        return Err("Missing RGB565 color frame".into());
    }
    capture(screen)?;
    let (w, h) = (size.0 as usize, size.1 as usize);
    let pixels = screen.capture.as_deref().unwrap();
    if pixels[w / 4] != 0xf800 || pixels[(h - 1) * w + 3 * w / 4] != 0xffff || pixels[0] != 0 {
        return Err("Wrong RGB565 colors, orientation or aspect".into());
    }
    if std::env::var("SDL_VIDEODRIVER").as_deref() == Ok("dummy")
        && device.display == super::Display::RotatedXrgb8888
    {
        screen.output.check_scanout()?;
        // The plain gameplay path skips the logical buffer. Exercise it on
        // the same retained frame and check the actual dummy SDL surface.
        screen.output.clear_smoke_buffers()?;
        let saved = screen.capture.take();
        if !screen.draw_latest(size, &mut frames, || {})? {
            return Err("Missing streamed color frame".into());
        }
        screen.capture = saved;
        screen.output.check_streamed_scanout()?;
    }
    let mut pause = pause::Menu::new("Pulse", Platform::MiyooMini);
    pause.draw(screen, size, None, &mut frames, || {})?;
    capture(screen)?;

    check_fit(screen, size)?;
    capture(screen)?;

    // A reset or restore retires the old image, even if no new frame arrives.
    sender.invalidate();
    let mut presented = false;
    if screen.draw_latest(size, &mut frames, || presented = true)?
        || !presented
        || screen.capture.as_ref().unwrap().iter().any(|&p| p != 0)
    {
        return Err("Retired frame did not clear without a game publication".into());
    }
    Ok(())
}

fn matches_area(pattern: &[u16], x: usize, y: usize, w: usize, h: usize, pixel: u16) -> bool {
    let overlap = |i: usize, n: usize, extent: usize| {
        let start = i * n;
        let end = start + n;
        (start / extent..=(end - 1) / extent)
            .map(move |j| (j, end.min((j + 1) * extent) - start.max(j * extent)))
    };
    let channels = |p: u16| [p >> 11, p >> 5 & 63, p & 31];
    let mut sums = [0; 3];
    for (sy, dy) in overlap(y, 144, h) {
        for (sx, dx) in overlap(x, 160, w) {
            for (sum, value) in sums.iter_mut().zip(channels(pattern[sy * 160 + sx])) {
                *sum += dx * dy * usize::from(value);
            }
        }
    }
    const AREA: usize = 160 * 144;
    sums.into_iter().zip(channels(pixel)).all(|(sum, value)| {
        let expected = (sum + AREA / 2) / AREA;
        expected.abs_diff(usize::from(value)) <= 1
    })
}

// Exercise fractional Fit at Game Boy resolution, without a ROM.
fn check_fit(screen: &mut Screen, size: (u32, u32)) -> AppResult<()> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let (mut sender, mut frames) = retroflux_video::frame_channel();
    let pattern: Vec<u16> = (0..160 * 144).map(|i: u16| i.wrapping_mul(3793)).collect();
    sender.submit_frame(VideoFrame {
        data: bytemuck::cast_slice(&pattern),
        width: 160,
        height: 144,
        pitch: 320,
        format: PixelFormat::Rgb565,
    });
    sender.publish(Geometry {
        width: 160,
        height: 144,
        aspect_ratio: Some(160.0 / 144.0),
    })?;
    // Compare to the exact footprint before rounding to RGB565. The scaler
    // rounds after each axis, so a boundary can differ by one channel step.
    let width = (160 * h + 72) / 144;
    let left = (w - width) / 2;
    for draw in 1..=2 {
        screen.capture.as_mut().unwrap().clear();
        if !screen.draw_latest(size, &mut frames, || {})? {
            return Err("Missing fractional Fit frame".into());
        }
        let pixels = screen.capture.as_deref().unwrap();
        if pixels.len() != w * h {
            return Err("Incomplete fractional Fit frame".into());
        }
        for (y, row) in pixels.chunks_exact(w).enumerate() {
            for (x, &pixel) in row.iter().enumerate() {
                let matches = if (left..left + width).contains(&x) {
                    matches_area(&pattern, x - left, y, width, h, pixel)
                } else {
                    pixel == 0
                };
                if !matches {
                    return Err(format!("Wrong Fit pixel at ({x}, {y}), draw {draw}").into());
                }
            }
        }
    }
    Ok(())
}

pub fn exercise(
    host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
    screen: &mut Screen,
    wakes: &Receiver<()>,
    device: super::Device,
) -> AppResult<()> {
    let size = device.size();
    screen.capture = Some(Vec::with_capacity((size.0 * size.1) as usize));
    fixtures(screen, device)?;
    let mut controls = Controls::default();
    let end = Instant::now() + Duration::from_secs(30);
    let wait = |ms| -> AppResult<()> {
        if Instant::now() >= end {
            return Err("Miyoo Pulse smoke timed out".into());
        }
        let _ = wakes.recv_timeout(Duration::from_millis(ms));
        Ok(())
    };
    while !retroflux_handheld::fixture_ready(&mut host.app) {
        host.update(screen)?;
        wait(10)?;
    }
    screen.output.tap(input::SPACE)?;
    if !events(host, &mut controls, &mut screen.output, device.volume_keys) || !host.app.playing() {
        return Err("SDL keyboard failed to launch Pulse".into());
    }
    host.app.game().unwrap().set_active(true);
    let mut sequence = 0;
    while sequence < 30 || !audio::played() {
        wait(100)?;
        host.app.take_playback_notice();
        if host.app.game().unwrap().finished() {
            host.app.close()?;
            return Err("Pulse stopped early".into());
        }
        if let Some(timing) = host.app.draw(screen, size, || {})?.presented {
            // During Reveal the selected game row covers the moving bar.
            if host.app.game().unwrap().transitioning() {
                continue;
            }
            if !screen.capture.as_ref().unwrap().contains(&0x07e0) {
                return Err("Missing Pulse bar".into());
            }
            sequence = timing.sequence;
        }
        if sequence >= 120 && !audio::played() {
            return Err("No nonzero SDL audio callback".into());
        }
    }
    screen.output.tap(input::ESCAPE)?;
    if !events(host, &mut controls, &mut screen.output, device.volume_keys) {
        return Err("Unexpected SDL quit".into());
    }
    host.app.draw(screen, size, || {})?;
    retroflux_handheld::verify_state(&mut host.app, end, || {
        let _ = wakes.recv_timeout(Duration::from_millis(50));
    })?;
    host.app.close()?;
    host.app.draw(screen, size, || {})?;
    println!(
        "Miyoo {}x{}: RGB565, SDL keys, Pulse ({sequence} publications), audio, pause, save preview and load OK",
        size.0, size.1
    );
    Ok(())
}
