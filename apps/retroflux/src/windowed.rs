//! The owner thread creates, steps and closes the native session. The main
//! thread owns the window and GPU; neither ever borrows the other's services.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use retroflux_core::{AvInfo, AvSink, Host, RumbleMotor, Session, Step};
use retroflux_input::{Gamepads, Keyboard, LiveInput};
use retroflux_libretro::Directories;
use retroflux_runtime::{PlaybackClock, PlaybackEvent, PlaybackLoop, StopPlayback, command_loop};
use retroflux_video::{FramePublisher, FrameReceiver, Presenter, Scale, frame_channel};
use retroflux_window::{Application, KeyCode, Window};
use triple_buffer::{Input, Output, TripleBuffer};

use super::controls::{Hotkey, hotkeys};
use super::persistence::{Pending, Persistence};
use super::recording::RecordingMode;
use super::sound::{Prepared, Sound};
use super::{AppResult, AudioCount, describe, finish, options, summary};

mod embedded;
pub(super) use embedded::{Game, Notice};
mod menu;
mod preview;
mod settings;
mod timing;
mod transport;
use transport::{Command, Interactive, Transport};

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
struct Status {
    settings: Option<Arc<settings::Snapshot>>,
    slot: preview::Slot,
    loaded: bool,
    indicator: Option<&'static str>,
    message: String,
}

// The launcher lends its controller context for the duration of playback.
// Lock only for the handoff, never on the frame path.
pub(super) type SharedPads = Arc<Mutex<Option<Gamepads>>>;

type GpuContext = (wgpu::Device, wgpu::Queue, wgpu::TextureFormat);

struct Connection {
    gpu: GpuContext,
    warmup: Option<Prepared>,
    notify: Box<dyn Fn() + Send>,
    pads: Option<SharedPads>,
}

/// Sent only after successful core initialization. Dropping `begin` cancels
/// startup if the window or GPU cannot be created.
struct DisplayPort {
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
    let (stop, pacing) = command_loop();
    let (ready, startup) = mpsc::channel();
    let mut presentation = timing::Presentation::default();
    thread::scope(|scope| -> AppResult<()> {
        let worker = thread::Builder::new()
            .name("retroflux-core".into())
            .spawn_scoped(scope, move || {
                Playback::run(
                    options::CorePath::Single(path),
                    content,
                    directories,
                    budget,
                    args,
                    pacing,
                    |port| ready.send(port).is_ok(),
                )
                .map_err(|error| describe(error.as_ref()))
            })?;
        // Failed loads and zero-step runs never need a window or audio device.
        let display = match startup.recv() {
            Ok(port) => show(port, scale, args, &mut presentation, stop),
            Err(_) => Ok(()),
        };
        let result = worker
            .join()
            .unwrap_or_else(|_| Err("emulation thread panicked".into()));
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

#[derive(Default)]
struct WindowAv {
    clock: PlaybackClock,
    gamepads_enabled: bool,
    pads: Option<Gamepads>,
    paused: bool,
}

impl AvSink for WindowAv {
    fn configure(&mut self, info: AvInfo) -> bool {
        self.clock.configure(info)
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
    prepared: Option<Prepared>,
    menu_pad: Option<menu::MenuPad>,
    settings: Option<settings::Settings>,
    saves: Option<Persistence>,
    status: Option<Input<Status>>,
    video: FramePublisher,
    input: LiveInput<KeyCode>,
    recording: RecordingMode,
    keys: Output<Keyboard<KeyCode>>,
    av: WindowAv,
    report: Report,
}

impl Playback {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.report.audio,
            input: &mut self.input,
            av: &mut self.av,
        }
    }

    fn new(args: &clap::ArgMatches) -> (Self, FrameReceiver, Input<Keyboard<KeyCode>>) {
        let (video, frames) = frame_channel();
        let (keys, receiver) = TripleBuffer::default().split();
        let playback = Self {
            prepared: None,
            menu_pad: None,
            settings: None,
            saves: None,
            status: None,
            video,
            input: super::controls::input(args),
            recording: RecordingMode::Off,
            keys: receiver,
            av: WindowAv {
                gamepads_enabled: !args.get_flag("no-gamepads")
                    && !args.contains_id("replay-input"),
                ..Default::default()
            },
            report: Report::default(),
        };
        (playback, frames, keys)
    }

    fn run(
        path: options::CorePath<'_>,
        content: Option<&Path>,
        directories: Directories,
        budget: Option<usize>,
        args: &clap::ArgMatches,
        pacing: PlaybackLoop<Command>,
        ready: impl FnOnce(DisplayPort) -> bool,
    ) -> AppResult<Report> {
        let (mut playback, frames, keys) = Self::new(args);
        let (mut session, mut prefs) =
            options::start(path, &mut playback.host(), content, directories, args)?;
        playback.settings = prefs
            .menu
            .take()
            .map(|files| settings::Settings::new(files, args, &playback.input));
        let (begin, start) = mpsc::channel();
        let (messages, status) = TripleBuffer::default().split();
        playback.status = Some(messages);
        let menu_keys = args.get_flag("game-menu").then(|| {
            let (pad, keys) = menu::channel();
            playback.menu_pad = Some(pad);
            keys
        });
        let result = (|| -> AppResult<()> {
            let (saves, recording, budget) =
                super::prepare_playback(&mut session, &mut playback.host(), args, budget)?;
            playback.recording = recording;
            if budget != Some(0)
                && ready(DisplayPort {
                    game_title: content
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
                let transfer = args.get_one::<String>("video-transfer").map(String::as_str);
                #[cfg(target_os = "linux")]
                if transfer != Some("cpu") {
                    session.connect_gpu(gpu, transfer == Some("gpu"))?;
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = gpu;
                    if transfer == Some("gpu") {
                        return Err("GPU transfer requires Linux".into());
                    }
                }
                playback.prepared = warmup;
                let pads = pads.filter(|_| playback.av.gamepads_enabled);
                if let Some(shared) = &pads {
                    playback.av.pads = shared.lock().ok().and_then(|mut pads| pads.take());
                } else if playback.av.gamepads_enabled {
                    playback.av.pads = Gamepads::new()
                        .inspect_err(|error| {
                            eprintln!("warning: gamepads unavailable, using keyboard only: {error}")
                        })
                        .ok();
                }
                let result = playback.play(&mut session, args, budget, pacing, notify);
                // Silence effects before save capture and teardown, including on error.
                if let Some(shared) = pads {
                    if let Some(pads) = &mut playback.av.pads {
                        pads.stop_rumble();
                        pads.pause_rumble(false);
                    }
                    if let Ok(mut slot) = shared.lock() {
                        *slot = playback.av.pads.take();
                    }
                } else {
                    playback.av.pads = None;
                }
                result?;
                if let Some(saves) = playback.saves.take() {
                    let steps = playback.report.steps;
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
        playback.recording.finish(playback.report.steps)?;
        playback.report.presentations = playback.video.presentations();
        playback.report.mode = playback.av.clock.current();
        Ok(playback.report)
    }

    fn play(
        &mut self,
        session: &mut impl Interactive<Error: std::fmt::Display>,
        args: &clap::ArgMatches,
        budget: Option<usize>,
        pacing: PlaybackLoop<Command>,
        mut notify: impl FnMut(),
    ) -> AppResult<()> {
        let mode = self
            .av
            .clock
            .current()
            .ok_or("missing initial AV settings")?;
        let mut sound = match self.prepared.take() {
            Some(prepared) => prepared.receive().map(|output| Sound::new(output, mode)),
            None => Sound::open(args, mode)?,
        };
        let directory = self
            .saves
            .as_ref()
            .map(|saves| &saves.directory)
            .unwrap_or_else(|| args.get_one::<std::path::PathBuf>("save-dir").unwrap())
            .clone();
        let mut transport = Transport::default();
        if let Some(settings) = &mut self.settings {
            if sound.is_none() {
                settings.front.sound = None;
            }
            settings.front.apply(&mut self.input, &mut transport);
            if let Some(menu) = &mut self.menu_pad {
                menu.shortcuts = settings.front.shortcuts;
            }
        }
        let mut snapshot = None;
        let interval = self.saves.as_ref().and_then(Persistence::autosave_interval);
        let mut last_save = Instant::now();
        let mut last_pads: Option<Instant> = None;
        let mut timing = timing::Timing::default();
        let mut deadline = Instant::now();
        let mut speed = None;
        loop {
            let due = if !self.av.paused {
                Some(deadline)
            } else if self.menu_pad.is_some() && self.av.pads.is_some() {
                Some(Instant::now() + Duration::from_millis(16))
            } else {
                None
            };
            let Some(event) = pacing.wait(due) else { break };
            // While paused, a timeout polls only menu input, never the core.
            if event == PlaybackEvent::Due && self.av.paused {
                if let (Some(menu), Some(pads)) = (&mut self.menu_pad, &mut self.av.pads)
                    && menu.sample(&mut pads.sample()[0], true)
                {
                    notify();
                }
                continue;
            }
            let manual = event == PlaybackEvent::Advance;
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
                    self.av.paused = true;
                    flush = true;
                }
                PlaybackEvent::Resume => {
                    if let Some(menu) = &mut self.menu_pad {
                        menu.resume();
                    }
                    self.av.paused = false;
                    self.av.clock.restart();
                    deadline = Instant::now();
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
                        if self.av.paused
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
                            settings.front.apply(&mut self.input, &mut transport);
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
                        self.av.paused,
                    );
                    match result {
                        Ok(text) => message = text,
                        Err(error) => {
                            self.end_command(action.clone(), error);
                            break;
                        }
                    }
                }
                PlaybackEvent::Due => {}
            }
            if let Some(pads) = &mut self.av.pads {
                match event {
                    PlaybackEvent::Pause | PlaybackEvent::Advance | PlaybackEvent::Resume => {
                        pads.pause_rumble(self.av.paused);
                    }
                    PlaybackEvent::Command(Command::Reset | Command::Load) => pads.stop_rumble(),
                    _ => {}
                }
            }
            let previous = transport.indicator;
            let next_speed = transport.speed(session.speed_request(), self.av.paused);
            if speed != next_speed {
                speed = next_speed;
                self.av.clock.set_speed(speed);
                session.apply_speed(speed.is_some());
                flush = true;
            }
            if flush {
                self.av.clock.restart();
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
                deadline = Instant::now();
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
            if let Some(pads) = &mut self.av.pads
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
            let before = self.report.steps;
            let late = self.av.clock.lateness(now);
            let mode = self.av.clock.current();
            // A manual step still produces and counts all core samples, but
            // must neither play a fragment nor queue it for resume.
            let (next, published) = if manual || transport.muted || speed.is_some() {
                self.advance(session, &mut None, budget, now)?
            } else {
                self.advance(session, &mut sound, budget, now)?
            };
            // Audio pressure can wake the loop without advancing a step.
            if self.report.steps != before
                && !manual
                && speed.is_none()
                && let Some(mode) = mode
            {
                timing.record(
                    self.report.steps,
                    now.elapsed(),
                    late,
                    mode.frames_per_second,
                );
            }
            if published {
                notify();
            }
            let Some(next) = next else { break };
            deadline = next;
            if interval.is_some_and(|limit| last_save.elapsed() >= limit)
                && let Some(mut saves) = self.saves.take()
            {
                if let Err(failure) = saves.autosave(session, &mut self.host()) {
                    let steps = self.report.steps;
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
                        ..Status::default()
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
    ) -> AppResult<(Option<Instant>, bool)> {
        if let Some(delay) = sound.as_mut().and_then(|s| s.pressure_delay(now)) {
            self.av.clock.restart();
            return Ok((Some(now + delay), false));
        }
        let stalled = self.av.clock.stalled(now);
        self.report.stalls += usize::from(stalled);
        self.report.worst_late = self.report.worst_late.max(self.av.clock.lateness(now));
        let mode = self
            .av
            .clock
            .current()
            .ok_or("missing initial AV settings")?;
        let mut frame = self.recording.advance(&mut self.input)?;
        let mut host = self.host();
        if let Some(frame) = &mut frame {
            host.input = frame;
        }
        let state =
            Sound::step(sound, session, host, mode, stalled).map_err(|error| error.to_string())?;
        let current = self.av.clock.current().ok_or("missing AV settings")?;
        let published = self.video.publish_sampled(current.geometry, now)?;
        self.report.steps += 1;
        if state == Step::Shutdown || budget == Some(self.report.steps) {
            return Ok((None, published));
        }
        let next = self
            .av
            .clock
            .next_deadline(now)
            .ok_or("invalid frame deadline")?;
        Ok((Some(next), published))
    }
}

impl DisplayPort {
    fn connect(
        self,
        window: Arc<Window>,
        control: StopPlayback<Command>,
        connection: Connection,
    ) -> AppResult<Display> {
        let mut display = Display {
            game_title: self.game_title,
            menu: None,
            menu_keys: self.menu_keys,
            video_settings: self.video_settings,
            applied_video: None,
            window,
            control,
            paused: false,
            status: self.status,
            overlay: Overlay::default(),
            label: None,
            holding: false,
            hotkeys: self.hotkeys,
            frames: self.frames,
            keyboard: Keyboard::default(),
            keys: self.keys,
        };
        display.focus(display.window.has_focus());
        self.begin
            .send(connection)
            .map_err(|_| "emulation stopped during startup")?;
        Ok(display)
    }
}

fn show(
    port: DisplayPort,
    scale: Scale,
    args: &clap::ArgMatches,
    presentation: &mut timing::Presentation,
    control: StopPlayback<Command>,
) -> AppResult<()> {
    let shaders = args
        .get_many::<std::path::PathBuf>("shader")
        .into_iter()
        .flatten()
        .map(std::fs::read_to_string)
        .collect::<Result<Vec<_>, _>>()?;
    retroflux_window::run(args.get_flag("fullscreen"), move |window, wake| {
        let mut presenter = Presenter::new(window.clone(), scale)?;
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
        let display = port.connect(
            window,
            control,
            Connection {
                gpu: presenter.gpu_context(),
                warmup: None,
                notify: Box::new(move || wake.frame_ready()),
                pads: None,
            },
        )?;
        Ok(Standalone {
            display,
            presenter,
            presentation,
        })
    })
}

struct Standalone<'a> {
    display: Display,
    presenter: Presenter,
    presentation: &'a mut timing::Presentation,
}

impl Application for Standalone<'_> {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        self.display.key(code, pressed);
    }
    fn focus(&mut self, focused: bool) {
        self.display.focus(focused);
    }
    fn redraw_deadline(&self) -> Option<Instant> {
        self.display.overlay.deadline()
    }
    fn draw(&mut self, window: &Window) -> AppResult<()> {
        self.display
            .draw(window, &mut self.presenter, self.presentation)
    }
}

#[derive(Default)]
struct Overlay {
    indicator: Option<&'static str>,
    notice: Option<(Instant, String)>,
    reset: Option<Instant>,
}

impl Overlay {
    fn press_reset(&mut self, now: Instant) -> bool {
        if self.reset.take().is_some_and(|end| now < end) {
            return true;
        }
        self.reset = Some(now + Duration::from_secs(3));
        false
    }

    fn apply_status(&mut self, status: Status, now: Instant) {
        self.indicator = status.indicator;
        self.notice =
            (!status.message.is_empty()).then(|| (now + Duration::from_secs(2), status.message));
    }

    fn deadline(&self) -> Option<Instant> {
        match (self.reset, self.notice.as_ref().map(|(end, _)| *end)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn label(&mut self, now: Instant) -> Option<&str> {
        if self.reset.is_some_and(|end| end <= now) {
            self.reset = None;
        }
        if self.notice.as_ref().is_some_and(|(end, _)| *end <= now) {
            self.notice = None;
        }
        if self.reset.is_some() {
            Some("Press H again to reset")
        } else {
            self.notice
                .as_ref()
                .map(|(_, text)| text.as_str())
                .or(self.indicator)
        }
    }
}

struct Display {
    game_title: String,
    applied_video: Option<settings::Video>,
    menu: Option<menu::Menu>,
    menu_keys: Option<mpsc::Receiver<menu::Input>>,
    video_settings: Option<settings::Video>,
    window: Arc<Window>,
    control: StopPlayback<Command>,
    status: Output<Status>,
    overlay: Overlay,
    label: Option<String>,
    holding: bool,
    paused: bool,
    hotkeys: BTreeMap<KeyCode, Hotkey>,
    frames: FrameReceiver,
    keyboard: Keyboard<KeyCode>,
    keys: Input<Keyboard<KeyCode>>,
}

impl Display {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        if self.menu.is_some() || (self.menu_keys.is_some() && code == KeyCode::F1) {
            if pressed {
                self.menu_key(code);
            }
            return;
        }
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
            Hotkey::Reset => {
                if self.overlay.press_reset(Instant::now()) {
                    self.control.command(Command::Reset);
                } else {
                    self.window.request_redraw();
                }
            }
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
        if !focused {
            if self.overlay.reset.take().is_some() {
                self.window.request_redraw();
            }
            if self.holding {
                self.holding = false;
                self.control.command(Command::HoldFast(false));
            }
        }
        self.keyboard.focus(focused);
        self.keys.write(self.keyboard.clone());
    }

    fn draw(
        &mut self,
        window: &Window,
        presenter: &mut Presenter,
        presentation: &mut timing::Presentation,
    ) -> AppResult<()> {
        while let Some(key) = self.menu_keys.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if window.has_focus() {
                match key {
                    menu::Input::Key(code, repeat) => self.menu_input(code, repeat),
                    menu::Input::Shortcut(action) if self.menu.is_none() => {
                        self.control.command(action)
                    }
                    _ => (),
                }
            }
        }
        let now = Instant::now();
        if self.status.update() {
            let status = std::mem::take(self.status.output_buffer_mut());
            if let Some(settings) = &status.settings {
                self.video_settings = Some(settings.front.video);
                if let Some(menu) = &mut self.menu {
                    menu.update(settings.clone());
                }
            }
            if let Some(menu) = &mut self.menu {
                menu.slot = status.slot.clone();
                if status.loaded {
                    self.menu_key(KeyCode::F1);
                }
            }
            self.overlay.apply_status(status, now);
        }
        if self.video_settings != self.applied_video
            && let Some(next) = self.video_settings
        {
            if let Err(error) = next.apply(presenter, self.applied_video) {
                eprintln!("Unable to apply screen effect: {error}");
                self.control.command(Command::EffectUnavailable);
                self.video_settings = Some(settings::Video {
                    scanlines: None,
                    ..next
                });
            }
            self.applied_video = self.video_settings;
        }
        let label = self.overlay.label(now);
        if let Some(menu) = &mut self.menu {
            if self.label.take().is_some() {
                presenter.set_notification(None);
                window.set_title("Retroflux");
            }
            return menu.draw(presenter, window, label, &mut self.frames);
        }
        if self.label.as_deref() != label {
            presenter.set_notification(label);
            self.label = label.map(str::to_owned);
            window.set_title(&label.map_or_else(
                || "Retroflux".to_owned(),
                |text| format!("Retroflux — {text}"),
            ));
        }
        let mut present = None;
        if presenter.draw_latest(window.inner_size().into(), &mut self.frames, || {
            window.pre_present_notify();
            present = Some(Instant::now());
        })? && let (Some(frame), Some(call)) = (self.frames.timing(), present)
        {
            presentation.record(frame, call);
        }
        Ok(())
    }
}
