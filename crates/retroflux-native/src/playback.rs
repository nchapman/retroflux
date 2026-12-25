mod cartridge;
#[cfg(all(feature = "libretro", target_os = "linux"))]
mod libretro;
mod settings;
mod transport;

use crate::log_launch;
use cartridge::Saves;
pub use cartridge::{Cartridge, EXTENSIONS};
use settings::Settings;
use std::borrow::BorrowMut;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;
use transport::Actions;

#[cfg(any(feature = "device", test))]
use retroflux_audio::Output;
use retroflux_audio::{Sound, SoundStats};
use retroflux_core::{AudioSink, AvInfo, Host, Session, StereoSample};
use retroflux_frontend::{Command as Action, Status};
#[cfg(all(test, feature = "gb"))]
use retroflux_gb::GameBoy;
use retroflux_input::{LiveInput, PLAYERS, Pad};
#[cfg(all(feature = "gles", target_os = "linux"))]
use retroflux_libretro::{GlesOutput, HardwareApi, OffscreenVideo};
use retroflux_player::{Command as Transport, NoFeedback, State, Stats};
#[cfg(test)]
use retroflux_pulse::Pulse;
use retroflux_runtime::StateSlots;
use retroflux_sdk::Emulator;
use retroflux_video::{FramePublisher, FrameReceiver};

type Player<V = FramePublisher> = retroflux_player::Player<NoFeedback, V>;

trait PlaybackVideo: retroflux_core::VideoSink + BorrowMut<FramePublisher> {
    fn capture_preview(&mut self) -> Option<Vec<u8>>;
}

impl PlaybackVideo for FramePublisher {
    fn capture_preview(&mut self) -> Option<Vec<u8>> {
        retroflux_frontend::preview::capture(self)
    }
}

#[cfg(all(feature = "gles", target_os = "linux"))]
impl PlaybackVideo for OffscreenVideo<FramePublisher> {
    fn capture_preview(&mut self) -> Option<Vec<u8>> {
        let Some((frame, geometry)) = self.inner().snapshot_gles() else {
            return self.inner_mut().capture_preview();
        };
        let rgba = self
            .capture_gles(&frame)
            .inspect_err(|error| eprintln!("Capturing GLES save preview: {error}"))
            .ok()?;
        let (width, height) = frame.size;
        retroflux_frontend::preview::capture_rgba(width, height, &rgba, geometry)
    }
}

pub enum Command {
    Pads([Pad; PLAYERS]),
    Pause,
    Suspend,
    Resume,
    Stop,
}

pub struct Playback {
    controls: Arc<Controls>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Playback {
    /// Starts paused. Resume when the event loop can present frames and has focus.
    /// `wake` runs on the worker after publication and once more on exit.
    pub(super) fn spawn(
        cartridge: Cartridge,
        wake: impl Fn() + Send + 'static,
        open: impl Fn(AvInfo, u8) -> Option<Sound> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        Self::worker(wake, move |player, worker| {
            cartridge.play(player, worker, open)
        })
    }

    #[cfg(all(feature = "gles", target_os = "linux"))]
    pub(super) fn spawn_gles(
        cartridge: Cartridge,
        wake: impl Fn() + Send + 'static,
        output: GlesOutput,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        Self::worker(wake, move |player, worker| {
            let player = player.map_video(|video| {
                OffscreenVideo::with_api(video, HardwareApi::SharedGles(output))
            });
            cartridge.play(player, worker, open_sound)
        })
    }

    fn worker(
        wake: impl Fn() + Send + 'static,
        run: impl FnOnce(Player, Worker<'_>) -> Result<(), String> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        let (mut player, frames) = Player::new(Instant::now());
        player.command(Transport::Pause, Instant::now());
        let controls = Arc::new(Controls::default());
        let pending = Arc::clone(&controls);
        let worker = thread::Builder::new()
            .name("retroflux-play".into())
            .spawn(move || {
                log_launch("worker started");
                let result = run(
                    player,
                    Worker {
                        controls: &pending,
                        wake: &wake,
                    },
                );
                // Publish completion before waking a sleeping event loop. The
                // JoinHandle itself won't be finished until after the wake.
                pending.state.lock().unwrap().finished = true;
                wake();
                result
            })?;
        Ok((
            Self {
                controls,
                worker: Some(worker),
            },
            frames,
        ))
    }

    pub fn send(&self, cmd: Command) {
        let mut state = self.controls.state.lock().unwrap();
        match cmd {
            Command::Pads(pads) => {
                if state.running {
                    state.pads = pads;
                }
                // Sample at the next deadline, not at the touch event rate.
                return;
            }
            Command::Pause | Command::Suspend => {
                state.running = false;
                state.pads = [Pad::default(); PLAYERS];
            }
            Command::Resume if state.running => return,
            Command::Resume => state.running = true,
            Command::Stop => state.stop = true,
        }
        state.queue.push_back(Event::Control(cmd));
        self.controls.changed.notify_one();
    }

    /// Commands and lifecycle changes share a FIFO, including while paused.
    pub fn command(&self, action: Action) {
        if action == Action::Quit {
            self.send(Command::Stop);
            return;
        }
        self.controls
            .state
            .lock()
            .unwrap()
            .queue
            .push_back(Event::Action(action));
        self.controls.changed.notify_one();
    }

    /// Drain on wake. In particular a later update cannot overwrite a load notice.
    pub fn try_status(&self) -> Option<Status> {
        // The display polls every draw; ordinary frames need no queue lock.
        if !self.controls.updated.load(Ordering::Acquire) {
            return None;
        }
        let mut state = self.controls.state.lock().unwrap();
        let status = state.updates.pop_front();
        if state.updates.is_empty() {
            self.controls.updated.store(false, Ordering::Release);
        }
        status
    }

    pub fn finished(&self) -> bool {
        self.controls.state.lock().unwrap().finished
            || self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stop and wait for teardown. Poll `finished` first on the event thread.
    pub fn join(mut self) -> Result<(), String> {
        self.send(Command::Stop);
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| "Playback worker panicked".to_owned())?
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        // Destroy can bypass the normal finished/join path. Release the
        // audio stream and looper waker before the event loop returns.
        if let Some(worker) = self.worker.take() {
            self.send(Command::Stop);
            let _ = worker.join();
        }
    }
}

// Hold the lock only to exchange snapshots, never while stepping, calling
// the host, or opening/closing the device. Even a slow open can't queue input.
#[derive(Default)]
struct Controls {
    state: Mutex<Pending>,
    changed: Condvar,
    updated: AtomicBool,
}

#[derive(Default)]
struct Pending {
    pads: [Pad; PLAYERS],
    running: bool,
    queue: VecDeque<Event>,
    updates: VecDeque<Status>,
    stop: bool,
    finished: bool,
}

enum Event {
    Control(Command),
    Action(Action),
}

impl Controls {
    fn publish(&self, status: Status) {
        let mut state = self.state.lock().unwrap();
        state.updates.push_back(status);
        self.updated.store(true, Ordering::Release);
    }

    fn next(&self, deadline: Option<Instant>) -> Event {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(event) = state.queue.pop_front() {
                // Don't reopen audio during teardown; still honor pending saves.
                if state.stop && matches!(event, Event::Control(Command::Resume)) {
                    continue;
                }
                return event;
            }
            if let Some(due) = deadline {
                let wait = due.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    return Event::Control(Command::Pads(state.pads));
                }
                state = self.changed.wait_timeout(state, wait).unwrap().0;
            } else {
                state = self.changed.wait(state).unwrap();
            }
        }
    }
}

#[cfg(any(feature = "device", test))]
fn initial_audio_rate(mode: AvInfo) -> f64 {
    // A video-only core can enable audio mid-step. Prime only the converter;
    // Sound must still receive the negotiated mode.
    if mode.sample_rate_hz == 0.0 {
        48_000.0
    } else {
        mode.sample_rate_hz
    }
}

#[cfg(feature = "device")]
pub(super) fn open_sound(mode: AvInfo, volume: u8) -> Option<Sound> {
    match Output::open(None, initial_audio_rate(mode), 32, volume) {
        Ok(output) => Some(Sound::new(output, mode)),
        Err(error) => {
            eprintln!("Retroflux: audio unavailable, continuing muted: {error}");
            None
        }
    }
}

// Sound forwards source samples to the host even when playing them. Accept
// them without retaining a recording, including when no device is available.
struct Discard;

impl AudioSink for Discard {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

fn play<E: Emulator>(
    mut cartridge: Cartridge,
    mut player: Player<impl PlaybackVideo>,
    worker: Worker<'_>,
    open: impl Fn(AvInfo, u8) -> Option<Sound>,
    load: cartridge::Loader<E>,
) -> Result<(), String> {
    let (path, directory) = cartridge.paths();
    std::fs::create_dir_all(directory).map_err(|e| format!("Opening saves: {e}"))?;
    let settings = Settings::open::<E>(path, directory).map_err(|e| e.to_string())?;
    let (mut session, bytes) =
        load(&mut cartridge, &settings.choices()).map_err(|e| e.to_string())?;
    let (_, directory) = cartridge.paths();
    log_launch("settings and core loaded");
    let slots = StateSlots::new(
        directory,
        E::INFO.name,
        E::INFO.version,
        Some(bytes.as_slice()),
    )
    .map_err(|e| format!("Opening state slots: {e}"))?;
    let name = E::INFO.name;
    // The host controls media volume. Only attenuate Pulse's continuous test tone.
    let volume = if E::INFO.name == retroflux_pulse::Pulse::INFO.name {
        10
    } else {
        100
    };
    let mode = session.av_info();
    if !player.configure(mode) {
        return Err(format!("Invalid {name} mode"));
    }
    let mut input = LiveInput::<()>::new(Default::default());
    let mut menu = Actions::new::<E>(settings, slots, &mut input);
    menu.saves = Saves::restore(
        &cartridge,
        &bytes,
        &mut session,
        &mut player.host(&mut Discard, &mut input),
    )
    .map_err(|e| format!("Opening saves: {e}"))?;
    drop(bytes);
    log_launch("state slots and saves ready");
    log_mode(name, E::INFO.version, mode);
    run(
        worker,
        name,
        &mut session,
        &mut player,
        &mut input,
        &mut menu,
        |mode| open(mode, volume),
    )?;
    menu.saves
        .checkpoint(&mut session, &mut player.host(&mut Discard, &mut input))
        .map_err(|e| format!("Saving {name}: {e:?}"))
}

fn log_mode(name: &str, version: &str, mode: AvInfo) {
    eprintln!(
        "{name} {version}: {}x{} at {:.3} Hz, {} Hz audio",
        mode.geometry.width, mode.geometry.height, mode.frames_per_second, mode.sample_rate_hz
    );
}

trait Menu<S: Session> {
    fn speed(&self) -> Option<f32>;
    fn audible(&self) -> bool;
    fn status(&mut self, paused: bool) -> Status;
    fn execute(
        &mut self,
        action: Action,
        session: &mut S,
        player: &mut Player<impl PlaybackVideo>,
        input: &mut LiveInput<()>,
    ) -> Result<Status, S::Error>;
    fn output_opened(&mut self, _session: &mut S, _rate_hz: u32) {}
    fn pause(&mut self, _session: &mut S, _host: &mut Host<'_>) -> Result<(), String> {
        Ok(())
    }
    /// Refresh the core override and report any change to the fast-forward indicator.
    fn refresh_speed(&mut self, _session: &mut S, _paused: bool) -> bool {
        false
    }
}

struct Worker<'a> {
    controls: &'a Controls,
    wake: &'a dyn Fn(),
}

fn run<S: Session>(
    Worker { controls, wake }: Worker<'_>,
    name: &str,
    session: &mut S,
    player: &mut Player<impl PlaybackVideo>,
    input: &mut LiveInput<()>,
    menu: &mut impl Menu<S>,
    open: impl Fn(AvInfo) -> Option<Sound>,
) -> Result<(), String>
where
    S::Error: std::fmt::Display,
{
    let mut sound: Option<Sound> = None;
    let mut announce = false;
    let mut first_frame = true;
    let mut started = None;
    while player.state() != State::Finished {
        let speed = menu.speed();
        announce |= menu.refresh_speed(session, player.state() == State::Paused);
        if speed != menu.speed() {
            if let Some(active) = &mut sound {
                active.pause();
            }
            player.set_speed(menu.speed(), Instant::now());
            announce = true;
        }
        match controls.next(player.deadline()) {
            Event::Action(action) => {
                let speed = menu.speed();
                let audible = menu.audible();
                let reset = action == Action::Reset;
                let update = menu
                    .execute(action, session, player, input)
                    .map_err(|e| e.to_string())?;
                if reset || update.loaded {
                    let publisher: &mut FramePublisher = player.video_sink_mut().borrow_mut();
                    publisher.invalidate();
                }
                if reset || update.loaded || speed != menu.speed() || audible != menu.audible() {
                    if let Some(active) = &mut sound {
                        if reset {
                            active.soft_reset();
                        } else {
                            active.pause();
                        }
                    }
                    player.set_speed(menu.speed(), Instant::now());
                }
                controls.publish(update);
                announce = false;
                wake();
            }
            Event::Control(Command::Stop) => break,
            Event::Control(command @ (Command::Pause | Command::Suspend)) => {
                // RetroArch 69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576:
                // retroarch.c:4774-4797 and audio/drivers/alsa.c:459-494
                // separate menu stop from freeing the PCM. Our callback
                // stays live and silent unless the host loses focus.
                if let Some(interval) = started.take() {
                    report(name, interval, player.stats(), sound.as_ref());
                }
                if matches!(command, Command::Suspend) {
                    if let Some(active) = sound.take() {
                        active.close();
                    }
                } else if let Some(active) = &mut sound {
                    active.pause();
                }
                if player.state() == State::Paused {
                    // Focus lost inside the menu: already checkpointed.
                    continue;
                }
                player.command(Transport::Pause, Instant::now());
                menu.pause(session, &mut player.host(&mut Discard, input))?;
                controls.publish(menu.status(true));
                wake();
            }
            Event::Control(Command::Resume) => {
                // Announce after the first step, even if it only repeats the last image.
                announce = true;
                if sound.as_ref().is_some_and(Sound::failed) {
                    sound = None; // Release the failed device before reopening.
                }
                if sound.is_none() {
                    log_launch("opening audio");
                    sound = open(player.mode().ok_or("Missing AV settings on resume")?);
                    if let Some(active) = &sound {
                        menu.output_opened(session, active.stats().output.rate);
                    }
                    log_launch(if sound.is_some() {
                        "audio ready"
                    } else {
                        "audio unavailable"
                    });
                } else {
                    log_launch("audio retained");
                }
                let now = Instant::now();
                started = Some(Interval {
                    start: now,
                    player: player.stats(),
                    sound: sound.as_ref().map(Sound::stats),
                });
                player.command(Transport::Resume, now);
            }
            Event::Control(Command::Pads(pads)) => {
                let now = Instant::now();
                let audible = menu.audible();
                if audible && let Some(delay) = sound.as_mut().and_then(|s| s.pressure_delay(now)) {
                    player.restart(now + delay);
                    continue;
                }
                input.set_pads(pads);
                let tick = player
                    .tick_with(now, &mut Discard, input, |mut host, mode, stalled| {
                        let Some(active) = sound.as_mut().filter(|_| audible) else {
                            return session.step(&mut host);
                        };
                        let (result, failure) = active.step(session, host, mode, stalled);
                        if let Some(error) = failure {
                            eprintln!("Retroflux: audio failed, continuing muted: {error:?}");
                            sound = None;
                        }
                        result
                    })
                    .map_err(|e| e.to_string())?;
                if tick.published && first_frame {
                    log_launch("first frame published");
                    first_frame = false;
                }
                let announce_now = announce && tick.stepped;
                if announce_now {
                    controls.publish(menu.status(false));
                    announce = false;
                }
                if tick.published || announce_now {
                    wake();
                }
            }
        }
    }
    if let Some(interval) = started {
        report(name, interval, player.stats(), sound.as_ref());
    }
    if let Some(active) = sound {
        active.close();
    }
    Ok(())
}

// A stream can now span several reported gameplay intervals.
struct Interval {
    start: Instant,
    player: Stats,
    sound: Option<SoundStats>,
}

fn report(name: &str, before: Interval, after: Stats, sound: Option<&Sound>) {
    let seconds = before.start.elapsed().as_secs_f64();
    let frames = after.steps - before.player.steps;
    let fps = frames as f64 / seconds.max(f64::EPSILON);
    eprintln!(
        "{name}: {frames} frames in {seconds:.2}s, {fps:.1} fps, {} stalls",
        after.stalls - before.player.stalls
    );
    if let (Some(sound), Some(start)) = (sound, before.sound) {
        let stats = sound.stats();
        let output = stats.output;
        eprintln!(
            "{name} audio: {} Hz, {} played, {} underruns, {} dropped, {} xruns, {} waits, {} timeouts",
            output.rate,
            output.played - start.output.played,
            output.underruns - start.output.underruns,
            output.dropped - start.output.dropped,
            output.xruns - start.output.xruns,
            stats.waits - start.waits,
            stats.timeouts - start.timeouts
        );
    }
}

#[cfg(test)]
mod tests;
