mod libretro;
#[cfg(all(target_os = "linux", feature = "gpu"))]
pub(super) mod native;
mod saves;
pub use saves::{content_id, restore_ram};
mod settings;
mod states;
mod transport;

use super::log_launch;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;
use transport::Actions;

use crate::{Command as Action, Status};
#[cfg(feature = "device-audio")]
use retroflux_audio::Output;
use retroflux_audio::{Sound, SoundStats};
use retroflux_core::{AudioSink, AvInfo, Session, StereoSample};
use retroflux_input::{LiveInput, PLAYERS, Pad};
use retroflux_libretro::LibretroSession;
use retroflux_player::{Command as Transport, Player, State, Stats};
use retroflux_video::FrameReceiver;

pub enum Command {
    Pads([Pad; PLAYERS]),
    Pause,
    Suspend,
    Resume,
    Stop,
}

pub(crate) enum Checkpoint {
    Sleep,
    Warm {
        ready: Arc<AtomicBool>,
        entered_pause: bool,
        disk: bool,
    },
    Deep {
        ready: Arc<AtomicBool>,
        disk: bool,
    },
}

impl Checkpoint {
    pub(crate) fn succeeded(&self) {
        if let Self::Warm { ready, .. } | Self::Deep { ready, .. } = self {
            ready.store(true, Ordering::Release);
        }
    }
}

pub struct Playback {
    controls: Arc<Controls>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Playback {
    /// Starts paused. Resume when the event loop can present frames and has focus.
    /// `wake` runs on the worker after publication and once more on exit.
    fn worker(
        prefer_rgb565: bool,
        #[cfg(all(target_os = "linux", feature = "gpu"))] native: Option<native::Changes>,
        wake: impl Fn() + Send + 'static,
        run: impl FnOnce(Player, Worker<'_>) -> Result<(), String> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        let (mut player, frames) = Player::new(Instant::now());
        if prefer_rgb565 {
            frames.prefer_rgb565();
        }
        player.command(Transport::Pause, Instant::now());
        let controls = Arc::new(Controls {
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            native,
            ..Controls::default()
        });
        let pending = Arc::clone(&controls);
        let worker = thread::Builder::new()
            .name("retroflux-play".into())
            .spawn(move || {
                let worker = Worker {
                    controls: &pending,
                    wake: &wake,
                };
                let _exit = OnExit(worker);
                log_launch("worker started");
                run(player, worker)
            })?;
        Ok((
            Self {
                controls,
                worker: Some(worker),
            },
            frames,
        ))
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub fn redraw_native(&self) {
        let mut state = self.controls.state.lock().unwrap();
        if self.controls.native.is_some() && !matches!(state.queue.back(), Some(Event::Redraw)) {
            state.queue.push_back(Event::Redraw);
            self.controls.changed.notify_one();
        }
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

    /// Queue after Pause or Suspend, with gameplay inhibited until the host cancels
    /// or restores. Rejections are ready immediately; queued replies wake the host.
    pub(crate) fn checkpoint(&self, kind: Checkpoint) -> mpsc::Receiver<Result<(), String>> {
        let (reply, result) = mpsc::channel();
        let mut state = self.controls.state.lock().unwrap();
        if state.stop || state.finished {
            let _ = reply.send(Err(STOPPED.into()));
        } else if !state.started
            && !(state.cold_ready
                && matches!(
                    kind,
                    Checkpoint::Warm { disk: true, .. } | Checkpoint::Deep { disk: true, .. }
                ))
        {
            let _ = reply.send(Err("Playback has not started".into()));
        } else {
            state.queue.push_back(Event::Checkpoint(kind, reply));
            self.controls.changed.notify_one();
        }
        result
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

    /// Startup stopped because the game's saves belong to another one.
    pub fn needs_consent(&self) -> bool {
        self.controls.consent.load(Ordering::Acquire)
    }

    pub(super) fn resume_receipt(&self) -> impl FnOnce() -> bool + use<> {
        let controls = self.controls.clone();
        move || controls.resume_saved.load(Ordering::Acquire)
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
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    native: Option<native::Changes>,
    state: Mutex<Pending>,
    changed: Condvar,
    updated: AtomicBool,
    consent: AtomicBool,
    resume_saved: AtomicBool,
}

#[derive(Default)]
struct Pending {
    pads: [Pad; PLAYERS],
    running: bool,
    queue: VecDeque<Event>,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    last_was_redraw: bool,
    updates: VecDeque<Status>,
    started: bool,
    cold_ready: bool,
    stop: bool,
    finished: bool,
}

enum Event {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    Redraw,
    Control(Command),
    Action(Action),
    Checkpoint(Checkpoint, mpsc::Sender<Result<(), String>>),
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
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            {
                // A swap can block long enough for another animation redraw to
                // arrive. Give each due frame one composition update, then leave
                // the next queued. Never step ahead of a command behind it.
                let redraw = matches!(state.queue.front(), Some(Event::Redraw));
                if redraw
                    && state.last_was_redraw
                    && state.queue.len() == 1
                    && deadline.is_some_and(|due| due <= Instant::now())
                {
                    state.last_was_redraw = false;
                    return Event::Control(Command::Pads(state.pads));
                }
                state.last_was_redraw = redraw;
            }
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

#[cfg(any(feature = "device-audio", test))]
fn initial_audio_rate(mode: AvInfo) -> f64 {
    // A video-only core can enable audio mid-step. Prime only the converter;
    // Sound must still receive the negotiated mode.
    if mode.sample_rate_hz == 0.0 {
        48_000.0
    } else {
        mode.sample_rate_hz
    }
}

#[cfg(feature = "device-audio")]
pub(super) fn open_sound(mode: AvInfo, volume: u8) -> Option<Sound> {
    match Output::open(initial_audio_rate(mode), 32, volume) {
        Ok(output) => Some(Sound::new(output, mode)),
        Err(error) => {
            retroflux_core::log!("Retroflux: audio unavailable, continuing muted: {error}");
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

fn log_mode(name: &str, version: &str, mode: AvInfo) {
    retroflux_core::log!(
        "{name} {version}: {}x{} at {:.3} Hz, {} Hz audio",
        mode.geometry.width,
        mode.geometry.height,
        mode.frames_per_second,
        mode.sample_rate_hz
    );
}

#[derive(Clone, Copy)]
struct Worker<'a> {
    controls: &'a Controls,
    wake: &'a dyn Fn(),
}

const STOPPED: &str = "Playback stopped before checkpoint";

impl Worker<'_> {
    fn checkpoint(
        self,
        kind: Checkpoint,
        reply: mpsc::Sender<Result<(), String>>,
        state: State,
        stream_open: bool,
        pause_capture: Option<String>,
        publish: impl FnOnce(bool) -> Result<String, String>,
    ) -> Result<(), String> {
        let mut pending = self.controls.state.lock().unwrap();
        let mut fatal = Ok(());
        let response = if pending.stop {
            Err(STOPPED.into())
        } else if state != State::Paused
            || (stream_open && !matches!(kind, Checkpoint::Warm { .. }))
        {
            Err("Playback is not suspended".into())
        } else {
            drop(pending);
            // The last worker event may be a manual pause from minutes ago.
            // Reuse only a capture made for this transition.
            let result = match kind {
                // The inhibited game hasn't moved. Don't change the battery
                // identity underneath an already acknowledged automatic state.
                Checkpoint::Deep { disk: true, .. } => Ok(String::new()),
                Checkpoint::Warm {
                    entered_pause: false,
                    ..
                } => publish(true),
                Checkpoint::Warm { disk: true, .. } if pause_capture.as_deref() == Some("") => {
                    publish(false)
                }
                _ => pause_capture.map_or_else(|| publish(true), Ok),
            };
            pending = self.controls.state.lock().unwrap();
            match result {
                Err(error) => {
                    fatal = Err(error.clone());
                    Err(error)
                }
                Ok(_) if pending.stop => Err(STOPPED.into()),
                Ok(warning) if !warning.is_empty() => Err(warning),
                Ok(_) => Ok(()),
            }
        };
        if response.is_ok() {
            kind.succeeded();
        }
        let _ = reply.send(response);
        drop(pending);
        (self.wake)();
        fatal
    }
}

// Keep this guard outside `run` so teardown completes before the last wake,
// including when the worker unwinds. The JoinHandle isn't finished yet.
struct OnExit<'a>(Worker<'a>);

impl Drop for OnExit<'_> {
    fn drop(&mut self) {
        let mut state = self.0.controls.state.lock().unwrap();
        state.finished = true;
        for event in state.queue.drain(..) {
            if let Event::Checkpoint(_, reply) = event {
                let _ = reply.send(Err(STOPPED.into()));
            }
        }
        drop(state);
        (self.0.wake)();
    }
}

#[cfg(feature = "theme-sounds")]
fn leased<'a, A, S>(
    lock: &'a std::sync::RwLock<()>,
    open: impl Fn(A) -> Option<S>,
) -> impl Fn(A) -> Option<(S, std::sync::RwLockReadGuard<'a, ()>)> {
    move |mode| {
        // Tuple fields drop in order: release the device after stream teardown.
        let lease = super::game_audio(lock)?;
        Some((open(mode)?, lease))
    }
}

#[cfg(all(feature = "theme-sounds", test))]
#[test]
fn menu_can_claim_audio_after_a_failed_open_or_closed_stream() {
    let device = std::sync::RwLock::new(());
    let open = leased(&device, |success: bool| {
        assert!(device.try_write().is_err());
        success.then(String::new)
    });
    assert!(open(false).is_none());
    assert!(device.try_write().is_ok());
    let stream = open(true).unwrap();
    assert!(device.try_write().is_err());
    drop(stream);
    assert!(device.try_write().is_ok());
}

fn run(
    worker @ Worker { controls, wake }: Worker<'_>,
    name: &str,
    session: &mut LibretroSession,
    player: &mut Player,
    input: &mut LiveInput<()>,
    menu: &mut Actions,
    open: impl Fn(AvInfo) -> Option<Sound>,
) -> Result<(), String> {
    // Cover both CPAL and host-provided opens, including device negotiation.
    #[cfg(feature = "theme-sounds")]
    let open = leased(&super::AUDIO_DEVICE, open);
    #[cfg(not(feature = "theme-sounds"))]
    let open = |mode| open(mode).map(|sound| (sound, ()));
    let mut sound: Option<(Sound, _)> = None;
    // Before the first resume a mute command sets the initial preference.
    // Once opened, only a working stream can be muted.
    let mut audio_pending = true;
    let mut announce = false;
    let mut first_frame = true;
    let mut started = None;
    let mut pause_capture = None;
    while player.state() != State::Finished {
        let speed = menu.speed();
        announce |= menu.refresh_speed(session, player.state() == State::Paused);
        if speed != menu.speed() {
            if let Some((active, _lease)) = &mut sound {
                active.pause();
            }
            player.set_speed(menu.speed(), Instant::now());
            announce = true;
        }
        // Consume a manual tick in the same FIFO turn as its request. Waiting
        // for a deadline would let another advance, save or resume overtake it.
        let event = match controls.next(player.deadline()) {
            Event::Action(Action::Advance) if player.state() == State::Paused => {
                player.command(Transport::Advance, Instant::now());
                Event::Control(Command::Pads([Pad::default(); PLAYERS]))
            }
            event => event,
        };
        // Only reuse an immediately preceding playing -> paused capture.
        // In a menu, frame advance or load may have changed both regions.
        let previous = pause_capture.take();
        match event {
            Event::Checkpoint(kind, reply) => {
                let disk = matches!(kind, Checkpoint::Warm { disk: true, .. });
                worker.checkpoint(
                    kind,
                    reply,
                    player.state(),
                    sound.is_some(),
                    previous,
                    |capture_battery| {
                        // RetroArch 69a4f0e runloop.c:7364-7367,7432-7435 locks
                        // autosave around iteration. Here only this worker reads
                        // core memory; the writer owns independent staged images.
                        let mut discard = Discard;
                        let host = &mut player.host(&mut discard, input);
                        let mut warning = if capture_battery {
                            menu.saves.checkpoint(session, host)?
                        } else {
                            String::new()
                        };
                        if disk && warning.is_empty() {
                            warning = menu.saves.sleep_resume(session, host)?;
                        }
                        // An already paused game has no new Pause transition
                        // to publish a failed checkpoint to the player.
                        if !warning.is_empty() {
                            controls.publish(menu.status(true));
                        }
                        Ok(warning)
                    },
                )?;
            }
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            Event::Redraw => {
                if session.presents_natively()
                    && let Some(display) = &controls.native
                {
                    display.redraw(session, controls, player.state() == State::Playing)?;
                }
            }
            Event::Action(action) => {
                let speed = menu.speed();
                let audible = menu.audible();
                let reset = action.is_reset();
                let audio = audio_pending || sound.as_ref().is_some_and(|(s, _)| !s.failed());
                let reply = menu
                    .execute(action, audio, session, player, input)
                    .map_err(|e| e.to_string())?;
                if reply.invalidate {
                    player.video_sink_mut().invalidate();
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    if let Some(display) = &controls.native {
                        display.invalidate();
                    }
                }
                let update = reply.status;
                if reset || update.loaded || speed != menu.speed() || audible != menu.audible() {
                    if let Some((active, _lease)) = &mut sound {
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
                    report(
                        name,
                        interval,
                        player.stats(),
                        sound.as_ref().map(|(s, _)| s),
                    );
                }
                if matches!(command, Command::Suspend) {
                    if let Some((active, _lease)) = sound.take() {
                        active.close();
                    }
                } else if let Some((active, _lease)) = &mut sound {
                    active.pause();
                }
                if player.state() == State::Paused {
                    // No menu transition. A barrier takes its own snapshot.
                    continue;
                }
                player.command(Transport::Pause, Instant::now());
                pause_capture = Some(menu.pause(session, player, input)?);
                player.set_speed(menu.speed(), Instant::now());
                controls.publish(menu.status(true));
                wake();
                // Finish the pause checkpoint before another fallible swap.
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                if let Some(display) = &controls.native {
                    display.flush_deferred(session, controls)?;
                }
            }
            Event::Control(Command::Resume) => {
                // Announce after the first step, even if it only repeats the last image.
                announce = true;
                if sound.as_ref().is_some_and(|(s, _)| s.failed()) {
                    sound = None; // Release the failed device before reopening.
                }
                if sound.is_none() {
                    audio_pending = false;
                    log_launch("opening audio");
                    sound = open(player.mode().ok_or("Missing AV settings on resume")?);
                    if let Some((active, _lease)) = &sound {
                        session.set_target_sample_rate(active.stats().output.rate);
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
                menu.saves.schedule(now);
                started = Some(Interval {
                    start: now,
                    player: player.stats(),
                    sound: sound.as_ref().map(|(s, _)| s.stats()),
                });
                player.command(Transport::Resume, now);
            }
            Event::Control(Command::Pads(pads)) => {
                let now = Instant::now();
                let manual = player.state() == State::Advancing;
                let audible = !manual && menu.audible();
                if audible
                    && let Some(delay) = sound.as_mut().and_then(|(s, _)| s.pressure_delay(now))
                {
                    player.restart(now + delay);
                    continue;
                }
                input.set_pads(pads);
                let tick = player
                    .tick_with(now, &mut Discard, input, |mut host, mode, stalled| {
                        let Some((active, _lease)) = sound.as_mut().filter(|_| audible) else {
                            return session.step(&mut host);
                        };
                        let (result, failure) = active.step(session, host, mode, stalled);
                        if let Some(error) = failure {
                            retroflux_core::log!(
                                "Retroflux: audio failed, continuing muted: {error:?}"
                            );
                            sound = None;
                        }
                        result
                    })
                    .map_err(|e| e.to_string())?;
                let published = tick.published;
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                let native = controls
                    .native
                    .as_ref()
                    .zip(session.take_native_presentation());
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                let published = native.is_some_and(|(display, activity)| {
                    display.record(controls, activity, tick.stepped, false)
                }) || published;
                if published && first_frame {
                    log_launch("first frame published");
                    first_frame = false;
                }
                if tick.stepped && player.state() != State::Finished {
                    if player.stats().steps == 1 {
                        controls.state.lock().unwrap().started = true;
                    }
                    announce |= menu.saves.after_step(
                        Instant::now,
                        session,
                        &mut player.host(&mut Discard, input),
                    )?;
                }
                let announce_now = (manual || announce) && tick.stepped;
                if announce_now {
                    if manual {
                        menu.after_advance(session, player, input)?;
                    }
                    controls.publish(menu.status(manual));
                    announce = false;
                }
                if published || announce_now {
                    wake();
                }
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                if tick.stepped
                    && player.state() != State::Finished
                    && let Some((display, activity)) = native
                    && activity.draws == 0
                {
                    display.flush_deferred(session, controls)?;
                }
            }
        }
    }
    if let Some(interval) = started {
        report(
            name,
            interval,
            player.stats(),
            sound.as_ref().map(|(s, _)| s),
        );
    }
    if let Some((active, _lease)) = sound {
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
    retroflux_core::log!(
        "{name}: {frames} frames in {seconds:.2}s, {fps:.1} fps, {} stalls",
        after.stalls - before.player.stalls
    );
    if let (Some(sound), Some(start)) = (sound, before.sound) {
        let stats = sound.stats();
        let output = stats.output;
        retroflux_core::log!(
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

#[test]
fn reveal_respects_release_without_an_extra_neutral_event() {
    use retroflux_input::Button;
    use retroflux_ui::clean::Transition;

    let mut accept = Pad::default();
    accept.buttons[Button::A as usize] = true;
    let mut right = Pad::default();
    right.buttons[Button::Right as usize] = true;
    let mut chord = Pad::default();
    chord.buttons[Button::L3 as usize] = true;
    chord.buttons[Button::R3 as usize] = true;

    for last in [Pad::default(), accept, chord] {
        let controls = Arc::<Controls>::default();
        let playback = Playback {
            controls: controls.clone(),
            worker: None,
        };
        let (_, frames) = Player::new(Instant::now());
        let mut game = super::Game::new(
            crate::Platform::TrimuiBrick,
            "Test".into(),
            playback,
            frames,
        );
        game.set_active(true);
        let screen = &mut game.screen;
        screen.portal.configure(Transition::Reveal);
        let now = Instant::now();
        screen.portal.tick(&mut screen.control, now, screen.cadence);
        assert!(game.transitioning());
        assert!(!game.pad(accept));
        if last == chord {
            assert!(!game.pad(Pad::default()));
        }
        assert!(!game.pad(last));
        let screen = &mut game.screen;
        screen.portal.tick(
            &mut screen.control,
            now + Transition::Reveal.duration(),
            screen.cadence,
        );
        assert!(!game.transitioning());
        if last != Pad::default() {
            assert!(!game.pad(last));
            assert_eq!(controls.state.lock().unwrap().pads[0], Pad::default());
            assert!(!game.pad(Pad::default()));
        }
        assert!(!game.pad(right));
        assert_eq!(controls.state.lock().unwrap().pads[0], right);
    }
}

#[cfg(test)]
mod tests;
