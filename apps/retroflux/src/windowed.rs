//! The owner thread creates, steps and closes the native session. The main
//! thread handles window events. Native playback presents from the core thread;
//! the composited path sends publications to the main thread's GPU.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use retroflux_core::{AvInfo, AvSink, Host, RumbleMotor, Session};
use retroflux_frontend::WgpuDisplay;
use retroflux_input::{Gamepads, Keyboard, LiveInput};
use retroflux_libretro::Pacing;
use retroflux_player::{Command as Control, Player, State, Stats, Tick};
use retroflux_runtime::{PlaybackEvent, PlaybackLoop, StopPlayback, command_loop};
use retroflux_video::{FrameReceiver, Presenter};
use retroflux_window::{Application, KeyCode, Window};
use triple_buffer::{Input, Output, TripleBuffer};

use super::config::{LaunchConfig, VideoTransfer};
use super::controls::{Hotkey, hotkeys};
use super::persistence::{Pending, Persistence};
use super::recording::RecordingMode;
use super::sound::{Prepared, Sound};
use super::{AppResult, AudioCount, describe, finish, options, summary};

mod embedded;
#[cfg(target_os = "linux")]
mod native;
pub(super) use embedded::{Game, Notice};
use retroflux_frontend::{Command, GameScreen, Platform, Status, pad as menu, preview};
mod settings;
mod timing;
mod transport;
use transport::{Interactive, Transport};

#[cfg(test)]
mod tests;

// The launcher lends its controller context for the duration of playback.
// Lock only for the handoff, never on the frame path.
pub(super) type SharedPads = Arc<Mutex<Option<Gamepads>>>;

type GpuContext = (wgpu::Device, wgpu::Queue, wgpu::TextureFormat);

struct Connection {
    gpu: Option<GpuContext>,
    warmup: Option<Prepared>,
    notify: Box<dyn Fn() + Send>,
    pads: Option<SharedPads>,
}

/// Sent only after successful core initialization. Dropping `begin` cancels
/// startup if the window or GPU cannot be created.
struct DisplayPort {
    #[cfg(target_os = "linux")]
    native: Option<native::Changes>,
    game_title: String,
    menu_keys: Option<mpsc::Receiver<menu::Input>>,
    video_settings: Option<settings::Video>,
    status: Output<Status>,
    hotkeys: BTreeMap<KeyCode, Hotkey>,
    frames: FrameReceiver,
    keys: Input<Keyboard<KeyCode>>,
    begin: Sender<Connection>,
}

#[derive(Default)]
struct Report {
    stats: Stats,
    presentations: usize,
    #[cfg(target_os = "linux")]
    direct: timing::Presentation,
    audio: AudioCount,
    mode: Option<AvInfo>,
    pending: Pending,
}

#[cfg(target_os = "linux")]
impl Report {
    fn finish_redraw(
        &mut self,
        activity: retroflux_libretro::NativePresentation,
        notify: impl FnOnce(),
    ) {
        // A timed-out acquire or stale swapchain can leave a paused menu
        // without another wake. Retry through the coalescing window loop so
        // newer UI wins and the session stays interruptible while occluded.
        if activity.draws == 0 {
            notify();
        }
        // Redraws are not new game frames or input samples.
        self.direct.draws += activity.draws;
    }
}

// A hardware request needs the real surface before device negotiation.
// Software cores can finish loading (or fail) without opening a window.
enum Startup {
    #[cfg(target_os = "linux")]
    Window(Sender<Arc<Window>>),
    Ready(Box<DisplayPort>),
}

pub(super) fn run(args: &LaunchConfig) -> AppResult<()> {
    let (stop, pacing) = command_loop();
    let (ready, startup) = mpsc::channel();
    let mut presentation = timing::Presentation::default();
    thread::scope(|scope| -> AppResult<()> {
        let worker = thread::Builder::new()
            .name("retroflux-core".into())
            .spawn_scoped(scope, move || {
                let request = (args.transfer == VideoTransfer::Auto && args.frames != Some(0))
                    .then(|| ready.clone());
                Playback::run_window(
                    args,
                    pacing,
                    |port| ready.send(Startup::Ready(Box::new(port))).is_ok(),
                    request,
                )
                .map_err(|error| describe(error.as_ref()))
            })?;
        let display = match startup.recv() {
            Ok(first) => show(first, startup, args, &mut presentation, stop),
            Err(_) => Ok(()),
        };
        let result = worker
            .join()
            .unwrap_or_else(|_| Err("emulation thread panicked".into()));
        #[cfg(target_os = "linux")]
        if let Ok(report) = &result
            && report.direct.draws != 0
        {
            report.direct.report_native();
            let draws = report.direct.draws;
            return finish_window(display, result, draws);
        }
        presentation.report();
        finish_window(display, result, presentation.draws)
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
            if report.stats.steps != 0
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
        report.stats.steps,
        report.presentations,
        report.audio,
        report.mode,
    );
    println!("Display: {draws} frames presented");
    println!(
        "Timing: {} resyncs, {:.2} ms worst step lateness (including stalls)",
        report.stats.stalls,
        report.stats.worst_late.as_secs_f64() * 1000.0
    );
    Ok(())
}

#[derive(Default)]
struct WindowAv {
    gamepads_enabled: bool,
    pads: Option<Gamepads>,
}

impl AvSink for WindowAv {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }

    fn supports_rumble(&self) -> bool {
        // Cores negotiate at load, before we open devices or know which ports support it.
        self.gamepads_enabled
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        self.pads
            .as_mut()
            .is_some_and(|pads| pads.set_rumble(port, motor, strength))
    }
}

struct Playback {
    #[cfg(target_os = "linux")]
    native: Option<native::Changes>,
    prepared: Option<Prepared>,
    menu_pad: Option<menu::MenuPad>,
    settings: Option<settings::Settings>,
    saves: Option<Persistence>,
    status: Option<Input<Status>>,
    player: Player<WindowAv>,
    input: LiveInput<KeyCode>,
    recording: RecordingMode,
    keys: Output<Keyboard<KeyCode>>,
    report: Report,
}

impl Playback {
    fn host(&mut self) -> Host<'_> {
        self.player.host(&mut self.report.audio, &mut self.input)
    }

    fn new(args: &LaunchConfig) -> (Self, FrameReceiver, Input<Keyboard<KeyCode>>) {
        let (player, frames) = Player::with_feedback(
            Instant::now(),
            WindowAv {
                gamepads_enabled: args.gamepads,
                ..Default::default()
            },
        );
        let (keys, receiver) = TripleBuffer::default().split();
        let playback = Self {
            #[cfg(target_os = "linux")]
            native: None,
            prepared: None,
            menu_pad: None,
            settings: None,
            saves: None,
            status: None,
            player,
            input: super::controls::input(&args.bindings),
            recording: RecordingMode::Off,
            keys: receiver,
            report: Report::default(),
        };
        (playback, frames, keys)
    }

    fn run(
        args: &LaunchConfig,
        pacing: PlaybackLoop<Command>,
        ready: impl FnOnce(DisplayPort) -> bool,
    ) -> AppResult<Report> {
        Self::run_window(args, pacing, ready, None)
    }

    fn run_window(
        args: &LaunchConfig,
        pacing: PlaybackLoop<Command>,
        ready: impl FnOnce(DisplayPort) -> bool,
        request: Option<Sender<Startup>>,
    ) -> AppResult<Report> {
        let (mut playback, frames, keys) = Self::new(args);
        let (mut session, mut prefs) =
            options::start_configured(&mut playback.host(), args, |core| {
                #[cfg(target_os = "linux")]
                if let Some(request) = request {
                    let scale = args.scale;
                    #[allow(unsafe_code)]
                    // SAFETY: Only standalone playback lends an unclaimed window.
                    // show() creates a wgpu surface only if negotiation declined it.
                    unsafe {
                        core.request_native_window(move || {
                            let (send, receive) = mpsc::channel();
                            request.send(Startup::Window(send)).ok()?;
                            retroflux_libretro::NativeWindow::new(receive.recv().ok()?, scale).ok()
                        })
                    };
                }
                #[cfg(not(target_os = "linux"))]
                let _ = (core, request);
            })?;
        #[cfg(target_os = "linux")]
        if session.presents_natively() {
            playback.native = Some(native::Changes::default());
        }
        playback.settings = prefs
            .menu
            .take()
            .map(|files| settings::Settings::new(files, args, &playback.input));
        let (begin, start) = mpsc::channel();
        let (messages, status) = TripleBuffer::default().split();
        playback.status = Some(messages);
        let menu_keys = args.game_menu.then(|| {
            let (pad, keys) = menu::channel();
            playback.menu_pad = Some(pad);
            keys
        });
        let result = (|| -> AppResult<()> {
            let (saves, recording, budget) =
                super::prepare_playback(&mut session, &mut playback.host(), args)?;
            playback.recording = recording;
            if budget != Some(0)
                && ready(DisplayPort {
                    #[cfg(target_os = "linux")]
                    native: playback.native.clone(),
                    game_title: args
                        .content
                        .as_deref()
                        .and_then(Path::file_stem)
                        .map(|stem| retroflux_library::game_title(&stem.to_string_lossy()))
                        .unwrap_or_else(|| session.core_name().to_owned()),
                    menu_keys,
                    video_settings: playback.settings.as_ref().map(|s| s.front.video),
                    status,
                    hotkeys: hotkeys(&playback.input),
                    frames,
                    keys,
                    begin,
                })
                && let Ok(connection) = start.recv()
            {
                playback.saves = Some(saves);
                let Connection {
                    gpu,
                    notify,
                    pads,
                    warmup,
                } = connection;
                let transfer = args.transfer;
                #[cfg(target_os = "linux")]
                if let Some(native) = &playback.native {
                    native.apply(&mut session, false)?;
                } else if transfer != VideoTransfer::Cpu {
                    session.connect_gpu(
                        gpu.ok_or("missing display GPU")?,
                        transfer == VideoTransfer::Gpu,
                    )?;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = gpu;
                    if transfer == VideoTransfer::Gpu {
                        return Err("GPU transfer requires Linux".into());
                    }
                }
                playback.prepared = warmup;
                let pads = pads.filter(|_| playback.player.feedback_mut().gamepads_enabled);
                if let Some(shared) = &pads {
                    playback.player.feedback_mut().pads =
                        shared.lock().ok().and_then(|mut pads| pads.take());
                } else if playback.player.feedback_mut().gamepads_enabled {
                    playback.player.feedback_mut().pads = Gamepads::new()
                        .inspect_err(|error| {
                            eprintln!("warning: gamepads unavailable, using keyboard only: {error}")
                        })
                        .ok();
                }
                let result = playback.play(&mut session, args, budget, pacing, notify);
                // Silence effects before save capture and teardown, including on error.
                if let Some(shared) = pads {
                    if let Some(pads) = &mut playback.player.feedback_mut().pads {
                        pads.stop_rumble();
                        pads.pause_rumble(false);
                    }
                    if let Ok(mut slot) = shared.lock() {
                        *slot = playback.player.feedback_mut().pads.take();
                    }
                } else {
                    playback.player.feedback_mut().pads = None;
                }
                result?;
                if let Some(saves) = playback.saves.take() {
                    let steps = playback.player.stats().steps;
                    playback.report.pending =
                        saves.capture(&mut session, &mut playback.host(), steps);
                }
            }
            if matches!(playback.recording, RecordingMode::Off) {
                playback.report.pending.options = Some(prefs.capture(&session));
            }
            Ok(())
        })();
        finish(result, session.close(&mut playback.host()))?;
        playback.report.stats = playback.player.stats();
        playback.recording.finish(playback.report.stats.steps)?;
        playback.report.presentations += playback.player.video().presentations();
        playback.report.mode = playback.player.mode();
        Ok(playback.report)
    }

    fn play(
        &mut self,
        session: &mut impl Interactive<Error: std::fmt::Display>,
        args: &LaunchConfig,
        budget: Option<usize>,
        pacing: PlaybackLoop<Command>,
        mut notify: impl FnMut(),
    ) -> AppResult<()> {
        let mode = self.player.mode().ok_or("missing initial AV settings")?;
        let mut sound = match self.prepared.take() {
            Some(prepared) => prepared.receive().map(|output| Sound::new(output, mode)),
            None => crate::sound::open(&args.audio, mode)?,
        };
        // Input recordings don't pin the output device. Do not let a live
        // device influence rate selection when recording or replaying.
        if matches!(self.recording, RecordingMode::Off)
            && let (Some(core), Some(output)) = (session.core(), &sound)
        {
            core.set_target_sample_rate(output.output_rate());
        }
        let directory = self
            .saves
            .as_ref()
            .map(|saves| &saves.directory)
            .unwrap_or(&args.directories.save)
            .clone();
        let mut transport = Transport::default();
        if let Some(settings) = &mut self.settings {
            if sound.is_none() {
                settings.front.sound = None;
            }
            settings.apply(&mut self.input, &mut transport);
            if let Some(menu) = &mut self.menu_pad {
                menu.shortcuts = settings.front.shortcuts;
            }
        }
        let mut snapshot = None;
        let interval = self.saves.as_ref().and_then(Persistence::autosave_interval);
        let mut last_save = Instant::now();
        let mut last_pads: Option<Instant> = None;
        let mut timing = timing::Timing::default();
        let mut speed = None;
        loop {
            let due = self.player.deadline().or_else(|| {
                (self.menu_pad.is_some() && self.player.feedback_mut().pads.is_some())
                    .then(|| Instant::now() + Duration::from_millis(16))
            });
            let Some(event) = pacing.wait(due) else { break };
            if event == PlaybackEvent::Redraw {
                #[cfg(target_os = "linux")]
                if let (Some(native), Some(core)) = (&self.native, session.core()) {
                    native.apply(core, true)?;
                    if let Some(activity) = core.take_native_presentation() {
                        self.report.finish_redraw(activity, &mut notify);
                    }
                }
                continue;
            }
            // While paused, a timeout polls only menu input, never the core.
            if event == PlaybackEvent::Due && self.player.state() == State::Paused {
                if let (Some(menu), Some(pads)) =
                    (&mut self.menu_pad, &mut self.player.feedback_mut().pads)
                    && menu.sample(&mut pads.sample()[0], true)
                {
                    notify();
                }
                continue;
            }
            // Paused and muted playback can process commands for a long time
            // without stepping the stream. Don't offer to unmute a lost device.
            if event != PlaybackEvent::Due && sound.as_ref().is_some_and(Sound::failed) {
                eprintln!("warning: audio output lost, continuing muted");
                sound = None;
                transport.muted = false;
                if let Some(settings) = &mut self.settings {
                    settings.front.sound = None;
                }
            }
            let manual = event == PlaybackEvent::Advance;
            // Like RetroArch 1.22.2 (69a4f0e), exclude paused time from both
            // manual frames and the first frame back on the realtime clock.
            if (manual || (event == PlaybackEvent::Resume && self.player.state() == State::Paused))
                && let Some(core) = session.core()
            {
                core.reset_frame_time();
            }
            let mut message = String::new();
            let mut flush = false;
            let refresh = matches!(
                event,
                PlaybackEvent::Pause
                    | PlaybackEvent::Command(
                        Command::Edit(_) | Command::EffectUnavailable | Command::ChangeDisc(_)
                    )
            );
            match &event {
                PlaybackEvent::Pause | PlaybackEvent::Advance => {
                    if let Some(core) = session.core() {
                        core.set_pacing(Pacing::FrameStepping);
                    }
                    self.player.command(
                        if manual {
                            Control::Advance
                        } else {
                            Control::Pause
                        },
                        Instant::now(),
                    );
                    flush = true;
                }
                PlaybackEvent::Resume => {
                    if let Some(core) = session.core() {
                        core.set_pacing(Pacing::Normal);
                    }
                    if let Some(menu) = &mut self.menu_pad {
                        menu.resume();
                    }
                    self.player.command(Control::Resume, Instant::now());
                }
                PlaybackEvent::Command(Command::Quit) => break,
                PlaybackEvent::Command(Command::EffectUnavailable) => {
                    if let Some(settings) = &mut self.settings {
                        settings.disable_effect();
                        message = "Scanlines unavailable".into();
                    }
                }
                PlaybackEvent::Command(Command::Edit(edit)) => {
                    if let Some(mut settings) = self.settings.take() {
                        if self.player.state() == State::Paused
                            && let Some(core) = session.core()
                        {
                            message = match settings.edit(edit.clone(), core, &mut self.host()) {
                                Ok(text) => text,
                                Err(error) if matches!(error.downcast_ref::<retroflux_libretro::CoreError>(), Some(e) if !matches!(e, retroflux_libretro::CoreError::Option { .. })) =>
                                {
                                    self.end_command(Command::Edit(edit.clone()), error);
                                    break;
                                }
                                Err(error) => {
                                    eprintln!("Unable to update settings: {error}");
                                    "Could not apply changes".into()
                                }
                            };
                            settings.apply(&mut self.input, &mut transport);
                            if let Some(menu) = &mut self.menu_pad {
                                menu.shortcuts = settings.front.shortcuts;
                            }
                        }
                        self.settings = Some(settings);
                    }
                }
                PlaybackEvent::Command(action) => {
                    flush = matches!(action, Command::Load | Command::Reset | Command::Mute);
                    let result = transport.execute(
                        action.clone(),
                        self,
                        session,
                        &directory,
                        sound.is_some(),
                        self.player.state() == State::Paused,
                    );
                    match result {
                        Ok(text) => message = text,
                        Err(error) => {
                            self.end_command(action.clone(), error);
                            break;
                        }
                    }
                }
                PlaybackEvent::Due | PlaybackEvent::Redraw => {}
            }
            let paused = self.player.state() != State::Playing;
            if let Some(pads) = &mut self.player.feedback_mut().pads {
                match event {
                    PlaybackEvent::Pause | PlaybackEvent::Advance | PlaybackEvent::Resume => {
                        pads.pause_rumble(paused);
                    }
                    PlaybackEvent::Command(Command::Reset | Command::Load) => pads.stop_rumble(),
                    _ => {}
                }
            }
            let previous = transport.indicator;
            let next_speed = transport.speed(session.speed_request(), paused);
            if speed != next_speed {
                speed = next_speed;
                self.player.set_speed(speed, Instant::now());
                if let Some(core) = session.core() {
                    core.set_fast_forward_ratio(speed);
                }
                flush = true;
            }
            if flush {
                if let Some(active) = &mut sound {
                    // Recording/replay rejects reset with a nonfatal notice.
                    if event == PlaybackEvent::Command(Command::Reset)
                        && matches!(self.recording, RecordingMode::Off)
                    {
                        active.soft_reset();
                    } else {
                        active.pause();
                    }
                }
                self.player.restart(Instant::now());
            }
            if refresh
                && let Some(settings) = &mut self.settings
                && let Some(core) = session.core()
            {
                settings.front.sound = sound.as_ref().map(|_| !transport.muted);
                match settings.snapshot(core) {
                    Ok(updated) => snapshot = Some(updated),
                    Err(error) => {
                        self.end_command(event, error);
                        break;
                    }
                }
            }
            if (refresh
                || previous != transport.indicator
                || !message.is_empty()
                || matches!(
                    event,
                    PlaybackEvent::Command(Command::Preview | Command::Slot(_))
                ))
                && let Some(status) = &mut self.status
            {
                status.write(Status {
                    settings: snapshot.clone(),
                    slot: transport.slot.clone(),
                    loaded: transport.loaded
                        && matches!(event, PlaybackEvent::Command(Command::Load)),
                    indicator: transport.indicator,
                    message,
                });
                notify();
            }
            if matches!(event, PlaybackEvent::Command(_) | PlaybackEvent::Pause) {
                continue;
            }
            let now = Instant::now();
            if !matches!(self.recording, RecordingMode::Play(_)) {
                self.sample_keys();
            }
            // Throttle gamepad polling during fast-forward so gilrs enumeration
            // does not run thousands of times per second.
            if let Some(pads) = &mut self.player.feedback_mut().pads
                && (speed.is_none()
                    || last_pads.is_none_or(|t| {
                        now.saturating_duration_since(t) >= Duration::from_millis(4)
                    }))
            {
                let mut sampled = pads.sample();
                if let Some(menu) = &mut self.menu_pad
                    && menu.sample(&mut sampled[0], false)
                {
                    notify();
                }
                self.input.set_pads(sampled);
                last_pads = Some(now);
            }
            let late = self
                .player
                .deadline()
                .map_or(Duration::ZERO, |d| now.saturating_duration_since(d));
            let mode = self.player.mode();
            // A manual step still produces and counts all core samples, but
            // must neither play a fragment nor queue it for resume.
            let tick = if manual || transport.muted || speed.is_some() {
                self.advance(session, &mut None, budget, now)?
            } else {
                self.advance(session, &mut sound, budget, now)?
            };
            #[cfg(target_os = "linux")]
            if self.native.is_some()
                && let Some(core) = session.core()
                && let Some(activity) = core.take_native_presentation()
            {
                self.report.presentations += activity.submissions;
                self.report.direct.draws += activity.draws;
                if let Some(call) = activity.last_call {
                    self.report.direct.record_native(now, call);
                }
            }
            // Audio pressure can wake the loop without advancing a step.
            if tick.stepped
                && !manual
                && speed.is_none()
                && let Some(mode) = mode
            {
                timing.record(
                    self.player.stats().steps,
                    now.elapsed(),
                    late,
                    mode.frames_per_second,
                );
            }
            if tick.published {
                notify();
            }
            if self.player.state() == State::Finished {
                break;
            }
            if interval.is_some_and(|limit| last_save.elapsed() >= limit)
                && let Some(mut saves) = self.saves.take()
            {
                if let Err(failure) = saves.autosave(session, &mut self.host()) {
                    let steps = self.player.stats().steps;
                    self.report.pending =
                        saves.after_failure(session, &mut self.host(), steps, failure);
                    break;
                }
                self.saves = Some(saves);
                last_save = Instant::now();
                if let Some(status) = &mut self.status {
                    status.write(Status {
                        settings: snapshot.clone(),
                        indicator: transport.indicator,
                        message: "Autosaved".into(),
                        slot: transport.slot.clone(),
                        loaded: false,
                    });
                    notify();
                }
            }
        }
        timing.report();
        if let Some(sound) = sound {
            sound.report();
        }
        Ok(())
    }

    fn end_command(&mut self, action: impl std::fmt::Debug, error: Box<dyn std::error::Error>) {
        if matches!(
            error.downcast_ref::<retroflux_libretro::CoreError>(),
            Some(retroflux_libretro::CoreError::Shutdown)
        ) {
            // Keep the normal exit capture path, just like Step::Shutdown.
            return;
        }
        self.saves = None;
        self.report.pending = Pending::failed_command(format!("{action:?}: {error}"));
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
    ) -> AppResult<Tick> {
        if let Some(delay) = sound.as_mut().and_then(|s| s.pressure_delay(now)) {
            self.player.restart(now + delay);
            return Ok(Tick::default());
        }
        let tick = self
            .player
            .tick_with(
                now,
                &mut self.report.audio,
                &mut self.input,
                |host, mode, stalled| -> AppResult<_> {
                    let mut frame = self.recording.advance(host.input)?;
                    let host = Host {
                        input: match &mut frame {
                            Some(frame) => frame,
                            None => host.input,
                        },
                        video: host.video,
                        audio: host.audio,
                        av: host.av,
                    };
                    Ok(Sound::step(sound, session, host, mode, stalled)
                        .map_err(|error| error.to_string())?)
                },
            )
            .map_err(|e| e.to_string())?;
        if budget == Some(self.player.stats().steps) {
            self.player.command(Control::Stop, now);
        }
        Ok(tick)
    }
}

impl DisplayPort {
    fn connect(
        self,
        platform: Platform,
        window: Arc<Window>,
        control: StopPlayback<Command>,
        connection: Connection,
    ) -> AppResult<Display> {
        let focused = window.has_focus();
        let control = Desktop {
            menu_keys: self.menu_keys,
            window,
            control,
            paused: false,
            status: self.status,
            holding: false,
            hotkeys: self.hotkeys,
            keyboard: Keyboard::default(),
            keys: self.keys,
        };
        let mut display = Display {
            screen: GameScreen::new(
                platform,
                self.game_title,
                self.frames,
                self.video_settings,
                control,
            ),
        };
        display.focus(focused);
        self.begin
            .send(connection)
            .map_err(|_| "emulation stopped during startup")?;
        Ok(display)
    }
}

fn show(
    first: Startup,
    startup: mpsc::Receiver<Startup>,
    args: &LaunchConfig,
    presentation: &mut timing::Presentation,
    control: StopPlayback<Command>,
) -> AppResult<()> {
    let shaders = args
        .shaders
        .iter()
        .map(std::fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()?;
    retroflux_window::run(args.fullscreen, move |window, wake| {
        #[cfg(not(target_os = "linux"))]
        let _ = startup;
        let port = match first {
            Startup::Ready(port) => *port,
            #[cfg(target_os = "linux")]
            Startup::Window(send) => {
                send.send(window.clone())
                    .map_err(|_| "window request cancelled")?;
                // The reply above releases the worker before we wait. On
                // window setup failure dropping the reply cancels its wait;
                // on load failure dropping the startup sender cancels ours.
                match startup.recv() {
                    Ok(Startup::Ready(port)) => *port,
                    Ok(Startup::Window(_)) => {
                        return Err("duplicate hardware window request".into());
                    }
                    // A failed load or empty replay has no display to attach.
                    // Dropping Wake exits the event loop and join reports the outcome.
                    Err(_) => return Ok(Standalone(None)),
                }
            }
        };
        let (presenter, gpu) = Renderer::new(&port, window.clone(), args.scale, shaders)?;
        let display = port.connect(
            Platform::Desktop,
            window,
            control,
            Connection {
                gpu,
                warmup: None,
                notify: Box::new(move || wake.frame_ready()),
                pads: None,
            },
        )?;
        Ok(Standalone(Some(Active {
            display,
            presenter,
            presentation,
        })))
    })
}

enum Renderer {
    Wgpu(Box<WgpuDisplay>),
    #[cfg(target_os = "linux")]
    Native(Box<native::Display>),
}

impl Renderer {
    fn new(
        port: &DisplayPort,
        window: Arc<Window>,
        scale: retroflux_video::Scale,
        shaders: Vec<String>,
    ) -> AppResult<(Self, Option<GpuContext>)> {
        #[cfg(not(target_os = "linux"))]
        let _ = port;
        #[cfg(target_os = "linux")]
        if let Some(changes) = &port.native {
            let display =
                native::Display::new(changes.clone(), scale, shaders, port.video_settings)?;
            return Ok((Self::Native(Box::new(display)), None));
        }
        let mut presenter = Presenter::new(window, scale)?;
        if !shaders.is_empty() {
            let passes = shaders
                .iter()
                .map(|wgsl| retroflux_video::ShaderPass {
                    size: retroflux_video::PassSize::Viewport,
                    wgsl,
                })
                .collect::<Vec<_>>();
            presenter.set_shader_passes(&passes)?;
        }
        let gpu = presenter.gpu_context();
        Ok((Self::Wgpu(Box::new(WgpuDisplay::new(presenter))), Some(gpu)))
    }
}

struct Standalone<'a>(Option<Active<'a>>);

struct Active<'a> {
    display: Display,
    presenter: Renderer,
    presentation: &'a mut timing::Presentation,
}

impl Application for Standalone<'_> {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        if let Some(active) = &mut self.0 {
            active.display.key(code, pressed);
        }
    }

    fn focus(&mut self, focused: bool) {
        if let Some(active) = &mut self.0 {
            active.display.focus(focused);
        }
    }

    fn redraw_deadline(&self) -> Option<Instant> {
        self.0.as_ref()?.display.screen.deadline()
    }

    fn draw(&mut self, window: &Window) -> AppResult<()> {
        let Some(active) = &mut self.0 else {
            return Ok(());
        };
        let screen = &mut active.display.screen;
        let size = window.inner_size().into();
        let draw = match &mut active.presenter {
            Renderer::Wgpu(display) => {
                let mut present = None;
                let draw = screen.draw(display.as_mut(), size, || {
                    window.pre_present_notify();
                    present = Some(Instant::now());
                })?;
                if let (Some(frame), Some(call)) = (draw.presented, present) {
                    active.presentation.record(frame, call);
                }
                draw
            }
            #[cfg(target_os = "linux")]
            Renderer::Native(display) => {
                let draw = screen.draw(display.as_mut(), size, || {})?;
                if display.take_wake() {
                    screen.control.control.redraw();
                }
                draw
            }
        };
        if draw.retry {
            window.request_redraw();
        }
        Ok(())
    }
}

struct Display {
    screen: GameScreen<Desktop>,
}

pub(crate) struct Desktop {
    menu_keys: Option<mpsc::Receiver<menu::Input>>,
    window: Arc<Window>,
    control: StopPlayback<Command>,
    status: Output<Status>,
    holding: bool,
    paused: bool,
    hotkeys: BTreeMap<KeyCode, Hotkey>,
    keyboard: Keyboard<KeyCode>,
    keys: Input<Keyboard<KeyCode>>,
}

impl retroflux_frontend::Control for Desktop {
    fn command(&mut self, action: Command) {
        self.control.command(action);
    }

    fn set_paused(&mut self, paused: bool) {
        self.focus(!paused && self.window.has_focus());
        self.paused = paused;
        self.control.set_paused(paused);
    }

    fn status(&mut self) -> Option<Status> {
        self.status
            .update()
            .then(|| std::mem::take(self.status.output_buffer_mut()))
    }

    fn input(&mut self) -> Option<menu::Input> {
        let rx = self.menu_keys.as_ref()?;
        if !self.window.has_focus() {
            rx.try_iter().for_each(drop);
            return None;
        }
        rx.try_recv().ok()
    }

    fn label(&mut self, text: Option<&str>) {
        self.window.set_title(&text.map_or_else(
            || "Retroflux".to_owned(),
            |text| format!("Retroflux — {text}"),
        ));
    }
}

impl Display {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        if self.screen.menu_open()
            || (self.screen.control.menu_keys.is_some() && code == KeyCode::F1)
        {
            if pressed {
                let Some(key) = crate::controls::menu_key(code) else {
                    return;
                };
                self.screen.key(key, false);
                self.screen.control.window.request_redraw();
            }
            return;
        }
        if pressed
            && self.screen.control.hotkeys.get(&code) == Some(&Hotkey::Reset)
            && !self.screen.confirm_reset(Instant::now())
        {
            self.screen.control.window.request_redraw();
            return;
        }
        self.screen.control.key(code, pressed);
    }

    fn focus(&mut self, focused: bool) {
        if !focused {
            self.screen.cancel_pointer();
            if self.screen.cancel_reset() {
                self.screen.control.window.request_redraw();
            }
        }
        self.screen
            .control
            .focus(focused && !self.screen.menu_open());
    }
}

impl Desktop {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        let Some(hotkey) = self.hotkeys.get(&code) else {
            self.keyboard.key(code, pressed);
            self.keys.write(self.keyboard.clone());
            return;
        };
        if *hotkey == Hotkey::HoldFast {
            if self.holding != pressed {
                self.holding = pressed;
                self.control.command(Command::HoldFast(pressed));
            }
            return;
        }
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
            Hotkey::Fullscreen => retroflux_window::toggle_fullscreen(&self.window),
            Hotkey::Reset => self.control.command(Command::Reset),
            Hotkey::ToggleFast => self.control.command(Command::ToggleFast),
            Hotkey::Mute => self.control.command(Command::Mute),
            Hotkey::Previous => self.control.command(Command::Slot(false)),
            Hotkey::Next => self.control.command(Command::Slot(true)),
            Hotkey::Load => self.control.command(Command::Load),
            Hotkey::Save => self.control.command(Command::Save),
            Hotkey::HoldFast => unreachable!(),
        }
    }

    fn focus(&mut self, focused: bool) {
        if !focused && self.holding {
            self.holding = false;
            self.control.command(Command::HoldFast(false));
        }
        self.keyboard.focus(focused);
        self.keys.write(self.keyboard.clone());
    }
}
