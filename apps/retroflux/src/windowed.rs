//! The owner thread creates, steps and closes the native session. The main
//! thread owns the window and GPU; neither ever borrows the other's services.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use retroflux_core::{AvInfo, Host, Session, Step};
use retroflux_input::{Gamepads, Keyboard, LiveInput};
use retroflux_libretro::Directories;
use retroflux_runtime::{PlaybackClock, PlaybackEvent, PlaybackLoop, StopPlayback, playback_loop};
use retroflux_video::{FramePublisher, FrameReceiver, Presenter, Scale, frame_channel};
use retroflux_window::{Application, KeyCode, Wake, Window};
use triple_buffer::{Input, Output, TripleBuffer};

use super::controls::{Hotkey, hotkeys};
use super::movie::Movie;
use super::persistence::{Pending, Persistence};
use super::sound::Sound;
use super::{AppResult, AudioCount, describe, finish, options, summary};

#[cfg(test)]
mod tests;

/// Sent only after successful core initialization. Dropping `begin` cancels
/// startup if the window or GPU cannot be created.
struct DisplayPort {
    hotkeys: BTreeMap<KeyCode, Hotkey>,
    frames: FrameReceiver,
    keys: Input<Keyboard<KeyCode>>,
    begin: Sender<Wake>,
}

#[derive(Default)]
struct Report {
    steps: usize,
    presentations: usize,
    audio: AudioCount,
    mode: Option<AvInfo>,
    stalls: usize,
    worst_late: Duration,
    pending: Pending,
}

pub(super) fn run(
    path: &Path,
    content: Option<&Path>,
    directories: Directories,
    budget: Option<usize>,
    args: &clap::ArgMatches,
) -> AppResult<()> {
    let scale = if args.get_flag("integer-scale") {
        Scale::Integer
    } else {
        Scale::Fit
    };
    let (stop, pacing) = playback_loop();
    let (ready, startup) = mpsc::channel();
    let mut draws = 0;
    thread::scope(|scope| -> AppResult<()> {
        let worker = thread::Builder::new()
            .name("retroflux-core".into())
            .spawn_scoped(scope, move || {
                Playback::run(path, content, directories, budget, args, pacing, ready)
                    .map_err(|error| describe(error.as_ref()))
            })?;
        // Failed loads and zero-step runs never need a window or audio device.
        let display = match startup.recv() {
            Ok(port) => show(port, scale, args.get_flag("fullscreen"), &mut draws, &stop),
            Err(_) => Ok(()),
        };
        stop.stop();
        let result = worker.join().map_err(|_| "emulation thread panicked")?;
        finish_window(display, result, draws)
    })
}

fn finish_window(
    display: AppResult<()>,
    result: Result<Report, String>,
    draws: usize,
) -> AppResult<()> {
    // Only a worker that completed teardown returns a report. A display
    // failure after playback must not discard its captured progress.
    let report = match (result, display) {
        (Err(core), Err(draw)) => {
            return Err(format!("{draw}; emulation also failed: {core}").into());
        }
        (Err(core), Ok(())) => return Err(core.into()),
        (Ok(report), Err(draw)) => {
            if report.steps != 0
                && let Err(save) = report.pending.commit()
            {
                return Err(format!("{draw}; saving also failed: {save}").into());
            }
            return Err(draw);
        }
        (Ok(report), Ok(())) => report,
    };
    report.pending.commit()?;
    summary(
        report.steps,
        report.presentations,
        report.audio,
        report.mode,
    );
    println!("Display: {draws} frames presented");
    println!(
        "Timing: {} resyncs, {:.2} ms worst step lateness (including stalls)",
        report.stalls,
        report.worst_late.as_secs_f64() * 1000.0
    );
    Ok(())
}

struct Playback {
    video: FramePublisher,
    input: LiveInput<KeyCode>,
    movie: Movie,
    keys: Output<Keyboard<KeyCode>>,
    clock: PlaybackClock,
    report: Report,
}

impl Playback {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.report.audio,
            input: &mut self.input,
            av: &mut self.clock,
        }
    }

    fn new(args: &clap::ArgMatches) -> (Self, FrameReceiver, Input<Keyboard<KeyCode>>) {
        let (video, frames) = frame_channel();
        let (keys, receiver) = TripleBuffer::default().split();
        let playback = Self {
            video,
            input: super::controls::input(args),
            movie: Movie::Off,
            keys: receiver,
            clock: PlaybackClock::default(),
            report: Report::default(),
        };
        (playback, frames, keys)
    }

    fn run(
        path: &Path,
        content: Option<&Path>,
        directories: Directories,
        budget: Option<usize>,
        args: &clap::ArgMatches,
        pacing: PlaybackLoop,
        ready: Sender<DisplayPort>,
    ) -> AppResult<Report> {
        let (mut playback, frames, keys) = Self::new(args);
        let (mut session, prefs) =
            options::start(path, &mut playback.host(), content, directories, args)?;
        let (begin, start) = mpsc::channel();
        let result =
            Persistence::restore(&mut session, &mut playback.host(), args).and_then(|saves| {
                playback.movie = Movie::start(args, &session)?;
                let budget = playback.movie.budget(budget)?;
                if budget != Some(0)
                    && ready
                        .send(DisplayPort {
                            hotkeys: hotkeys(&playback.input),
                            frames,
                            keys,
                            begin,
                        })
                        .is_ok()
                    && let Ok(wake) = start.recv()
                {
                    playback.play(&mut session, args, budget, pacing, || wake.frame_ready())?;
                    let steps = playback.report.steps;
                    playback.report.pending =
                        saves.capture(&mut session, &mut playback.host(), steps);
                }
                if matches!(playback.movie, Movie::Off) {
                    playback.report.pending.options = Some(prefs.capture(&session));
                }
                Ok(())
            });
        finish(result, session.close(&mut playback.host()))?;
        playback.movie.finish(playback.report.steps)?;
        playback.report.presentations = playback.video.presentations();
        playback.report.mode = playback.clock.current();
        Ok(playback.report)
    }

    fn play(
        &mut self,
        session: &mut impl Session<Error: std::fmt::Display>,
        args: &clap::ArgMatches,
        budget: Option<usize>,
        pacing: PlaybackLoop,
        mut notify: impl FnMut(),
    ) -> AppResult<()> {
        let mut pads = if args.get_flag("no-gamepads") || matches!(self.movie, Movie::Play(_)) {
            None
        } else {
            Gamepads::new()
                .inspect_err(|error| {
                    eprintln!("warning: gamepads unavailable, using keyboard only: {error}")
                })
                .ok()
        };
        let mode = self.clock.current().ok_or("missing initial AV settings")?;
        let mut sound = Sound::open(args, mode)?;
        let mut deadline = Some(Instant::now());
        while let Some(event) = pacing.wait(deadline) {
            if event != PlaybackEvent::Due {
                self.clock.restart();
            }
            let manual = event == PlaybackEvent::Advance;
            if event == PlaybackEvent::Pause || manual {
                if let Some(active) = &mut sound {
                    active.pause();
                }
                if !manual {
                    deadline = None;
                    continue;
                }
            }
            let now = Instant::now();
            if !matches!(self.movie, Movie::Play(_)) {
                self.sample_keys();
            }
            if let Some(pads) = &mut pads {
                self.input.set_pads(pads.sample());
            }
            // A manual step still produces and counts all core samples, but
            // must neither play a fragment nor queue it for resume.
            let (next, published) = if manual {
                self.advance(session, &mut None, budget, now)?
            } else {
                self.advance(session, &mut sound, budget, now)?
            };
            if published {
                notify();
            }
            let Some(next) = next else { break };
            deadline = (!manual).then_some(next);
        }
        if let Some(sound) = sound {
            sound.report();
        }
        Ok(())
    }

    fn sample_keys(&mut self) {
        if self.keys.update() {
            self.input
                .set_keyboard(std::mem::take(self.keys.output_buffer_mut()));
        }
    }

    fn advance(
        &mut self,
        session: &mut impl Session<Error: std::fmt::Display>,
        sound: &mut Option<Sound>,
        budget: Option<usize>,
        now: Instant,
    ) -> AppResult<(Option<Instant>, bool)> {
        let stalled = self.clock.stalled(now);
        self.report.stalls += usize::from(stalled);
        self.report.worst_late = self.report.worst_late.max(self.clock.lateness(now));
        let mode = self.clock.current().ok_or("missing initial AV settings")?;
        let mut frame = self.movie.advance(&mut self.input)?;
        let mut host = self.host();
        if let Some(frame) = &mut frame {
            host.input = frame;
        }
        let state =
            Sound::step(sound, session, host, mode, stalled).map_err(|error| error.to_string())?;
        let current = self.clock.current().ok_or("missing AV settings")?;
        let published = self.video.publish(current.geometry)?;
        self.report.steps += 1;
        if state == Step::Shutdown || budget == Some(self.report.steps) {
            return Ok((None, published));
        }
        let next = self
            .clock
            .next_deadline(now)
            .ok_or("invalid frame deadline")?;
        Ok((Some(next), published))
    }
}

fn show(
    port: DisplayPort,
    scale: Scale,
    fullscreen: bool,
    draws: &mut usize,
    control: &StopPlayback,
) -> AppResult<()> {
    retroflux_window::run(fullscreen, move |window, wake| {
        let mut display = Display {
            presenter: Presenter::new(window.clone(), scale)?,
            window: window.clone(),
            control,
            paused: false,
            hotkeys: port.hotkeys,
            frames: port.frames,
            keyboard: Keyboard::default(),
            keys: port.keys,
            draws,
        };
        display.focus(window.has_focus());
        port.begin
            .send(wake)
            .map_err(|_| "emulation stopped during startup")?;
        Ok(display)
    })
}

struct Display<'a> {
    window: Arc<Window>,
    control: &'a StopPlayback,
    paused: bool,
    hotkeys: BTreeMap<KeyCode, Hotkey>,
    presenter: Presenter,
    frames: FrameReceiver,
    keyboard: Keyboard<KeyCode>,
    keys: Input<Keyboard<KeyCode>>,
    draws: &'a mut usize,
}

impl Application for Display<'_> {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        let Some(hotkey) = self.hotkeys.get(&code) else {
            self.keyboard.key(code, pressed);
            self.keys.write(self.keyboard.clone());
            return;
        };
        if !pressed {
            return;
        }
        match hotkey {
            Hotkey::Pause => {
                self.paused = !self.paused;
                self.control.set_paused(self.paused);
            }
            Hotkey::Advance => {
                self.paused = true;
                self.control.advance();
            }
            Hotkey::Fullscreen => return retroflux_window::toggle_fullscreen(&self.window),
        }
        self.window.set_title(if self.paused {
            "Retroflux — Paused"
        } else {
            "Retroflux"
        });
    }

    fn focus(&mut self, focused: bool) {
        self.keyboard.focus(focused);
        self.keys.write(self.keyboard.clone());
    }

    fn draw(&mut self, window: &Window) -> AppResult<()> {
        let Some((video, geometry)) = self.frames.latest() else {
            return Ok(());
        };
        if self
            .presenter
            .draw(window.inner_size().into(), video, geometry, || {
                window.pre_present_notify()
            })?
        {
            *self.draws += 1;
        }
        Ok(())
    }
}
