mod cartridge;

pub use cartridge::Cartridge;
use cartridge::Saves;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use retroflux_audio::{Output, Sound};
use retroflux_core::{AudioSink, AvInfo, Session, StereoSample};
use retroflux_gb::GameBoy;
use retroflux_input::{LiveInput, PLAYERS, Pad};
use retroflux_player::{Command as Transport, Player, State, Stats};
use retroflux_pulse::Pulse;
use retroflux_runtime::AutosaveError;
use retroflux_sdk::{Content, Emulator, NativeSession};
use retroflux_video::FrameReceiver;

pub enum Command {
    Pad(Pad),
    Pause,
    Resume,
    Stop,
}

pub struct Playback {
    controls: Arc<Controls>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Playback {
    /// Starts paused. Resume when the activity can present frames and has focus.
    /// `wake` runs on the worker after publication and once more on exit.
    pub fn start(
        cartridge: Cartridge,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        Self::spawn(cartridge, wake, open_sound)
    }

    fn spawn(
        cartridge: Cartridge,
        wake: impl Fn() + Send + 'static,
        open: impl Fn(AvInfo, u8) -> Option<Sound> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        let (player, frames) = Player::new(Instant::now());
        let controls = Arc::new(Controls::default());
        let pending = Arc::clone(&controls);
        let worker = thread::Builder::new()
            .name("retroflux-play".into())
            .spawn(move || {
                let result = match cartridge {
                    Cartridge::Pulse(_) => play::<Pulse>(cartridge, player, &pending, open, &wake),
                    Cartridge::GameBoy { .. } => {
                        play::<GameBoy>(cartridge, player, &pending, open, &wake)
                    }
                };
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
            Command::Pad(pad) => {
                if state.running {
                    state.pad = pad;
                }
                // Sample at the next deadline, not at the touch event rate.
                return;
            }
            Command::Pause => {
                state.running = false;
                state.interrupted = true;
                state.pad = Pad::default();
            }
            Command::Resume => state.running = true,
            Command::Stop => state.stop = true,
        }
        self.controls.changed.notify_one();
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
        // audio stream and looper waker before the activity returns.
        if let Some(worker) = self.worker.take() {
            self.send(Command::Stop);
            let _ = worker.join();
        }
    }
}

// Hold the lock only to exchange snapshots, never while stepping, calling
// Android, or opening/closing the device. Even a slow open can't queue input.
#[derive(Default)]
struct Controls {
    state: Mutex<Pending>,
    changed: Condvar,
}

#[derive(Default)]
struct Pending {
    pad: Pad,
    running: bool,
    interrupted: bool,
    stop: bool,
    finished: bool,
}

impl Controls {
    fn next(&self, deadline: Option<Instant>) -> Command {
        let mut state = self.state.lock().unwrap();
        loop {
            if state.stop {
                return Command::Stop;
            }
            if let Some(due) = deadline {
                // Even a pause immediately followed by resume must discard
                // the old audio queue and rebase the clock.
                if state.interrupted {
                    return Command::Pause;
                }
                let wait = due.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    return Command::Pad(state.pad);
                }
                state = self.changed.wait_timeout(state, wait).unwrap().0;
            } else if state.running {
                state.interrupted = false;
                return Command::Resume;
            } else {
                state = self.changed.wait(state).unwrap();
            }
        }
    }
}

fn open_sound(mode: AvInfo, volume: u8) -> Option<Sound> {
    match Output::open(None, mode.sample_rate_hz, 32, volume) {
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
    cartridge: Cartridge,
    mut player: Player,
    controls: &Controls,
    open: impl Fn(AvInfo, u8) -> Option<Sound>,
    wake: impl Fn(),
) -> Result<(), String> {
    let bytes = cartridge.read().map_err(|e| e.to_string())?;
    let mut session =
        NativeSession::<E>::load(Content::Bytes(&bytes)).map_err(|e| e.to_string())?;
    let name = E::INFO.name;
    // Android controls media volume. Only attenuate Pulse's continuous test tone.
    let volume = match cartridge {
        Cartridge::Pulse(_) => 10,
        Cartridge::GameBoy { .. } => 100,
    };
    let mode = session.av_info();
    if !player.configure(mode) {
        return Err(format!("Invalid {name} mode"));
    }
    player.command(Transport::Pause, Instant::now());
    let mut input = LiveInput::<()>::new(Default::default());
    let mut saves = Saves::restore(
        &cartridge,
        &bytes,
        &mut session,
        &mut player.host(&mut Discard, &mut input),
    )
    .map_err(|e| format!("Opening saves: {e}"))?;
    drop(bytes);
    eprintln!(
        "{name} {}: {}x{} at {:.3} Hz, {} Hz audio",
        E::INFO.version,
        mode.geometry.width,
        mode.geometry.height,
        mode.frames_per_second,
        mode.sample_rate_hz
    );
    let mut sound = None;
    let mut started = None;
    while player.state() != State::Finished {
        match controls.next(player.deadline()) {
            Command::Stop => break,
            Command::Pause => {
                player.command(Transport::Pause, Instant::now());
                if let Some((start, before)) = started.take() {
                    report(name, start, before, player.stats(), sound.as_ref());
                }
                sound = None;
                match saves.checkpoint(&mut session, &mut player.host(&mut Discard, &mut input)) {
                    Ok(()) => (),
                    Err(AutosaveError::Capture(e)) => return Err(format!("Reading save: {e}")),
                    Err(AutosaveError::Publish(e)) => {
                        eprintln!("{name}: save failed, will retry: {e}")
                    }
                }
            }
            Command::Resume => {
                sound = open(mode, volume);
                let now = Instant::now();
                started = Some((now, player.stats()));
                player.command(Transport::Resume, now);
            }
            Command::Pad(pad) => {
                let now = Instant::now();
                if let Some(delay) = sound.as_mut().and_then(|s| s.pressure_delay(now)) {
                    player.restart(now + delay);
                    continue;
                }
                let mut pads = [Pad::default(); PLAYERS];
                pads[0] = pad;
                input.set_pads(pads);
                let tick = player
                    .tick_with(now, &mut Discard, &mut input, |mut host, mode, stalled| {
                        let Some(active) = &mut sound else {
                            return session.step(&mut host);
                        };
                        let (result, failure) = active.step(&mut session, host, mode, stalled);
                        if let Some(error) = failure {
                            eprintln!("Retroflux: audio failed, continuing muted: {error:?}");
                            sound = None;
                        }
                        result
                    })
                    .map_err(|e| e.to_string())?;
                if tick.published {
                    wake();
                }
            }
        }
    }
    if let Some((start, before)) = started {
        report(name, start, before, player.stats(), sound.as_ref());
    }
    saves
        .checkpoint(&mut session, &mut player.host(&mut Discard, &mut input))
        .map_err(|e| format!("Saving {name}: {e:?}"))
}

fn report(name: &str, start: Instant, before: Stats, after: Stats, sound: Option<&Sound>) {
    let seconds = start.elapsed().as_secs_f64();
    let frames = after.steps - before.steps;
    let fps = frames as f64 / seconds.max(f64::EPSILON);
    eprintln!(
        "{name}: {frames} frames in {seconds:.2}s, {fps:.1} fps, {} stalls",
        after.stalls - before.stalls
    );
    if let Some(sound) = sound {
        let stats = sound.stats();
        let output = stats.output;
        eprintln!(
            "{name} audio: {} Hz, {} played, {} underruns, {} dropped, {} xruns, {} waits, {} timeouts",
            output.rate,
            output.played,
            output.underruns,
            output.dropped,
            output.xruns,
            stats.waits,
            stats.timeouts
        );
    }
}

#[cfg(test)]
mod tests;
