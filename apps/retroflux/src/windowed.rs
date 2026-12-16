use std::path::Path;
use std::time::{Duration, Instant};

use retroflux_core::{Host, Step};
use retroflux_input::{Gamepads, LiveInput};
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_runtime::PlaybackClock;
use retroflux_video::{Presenter, Scale, SoftwareVideo};
use retroflux_window::{Application, KeyCode, Window};

use super::sound::Sound;
use super::{AppResult, AudioCount, finish, summary};

struct Playback {
    video: SoftwareVideo,
    audio: AudioCount,
    input: LiveInput<KeyCode>,
    clock: PlaybackClock,
    steps: usize,
    draws: usize,
    stalls: usize,
    worst_late: Duration,
}

impl Playback {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.clock,
        }
    }
}

pub(super) fn run(
    core: LibretroCore,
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
    let mut playback = Playback {
        input: super::controls::input(args),
        video: SoftwareVideo::default(),
        audio: AudioCount::default(),
        clock: PlaybackClock::default(),
        steps: 0,
        draws: 0,
        stalls: 0,
        worst_late: Duration::ZERO,
    };
    let mut session = core.start(&mut playback.host(), content, directories)?;
    // Keep ownership outside the event loop: even window/GPU initialization
    // failures must unload content and deinitialize with the live host.
    let mut sound = None;
    let result = if budget == Some(0) {
        Ok(())
    } else {
        retroflux_window::run(args.get_flag("fullscreen"), |window| {
            let presenter = Presenter::new(window, scale)?;
            let mode = playback
                .clock
                .current()
                .ok_or("missing initial AV settings")?;
            sound = Sound::open(args, mode)?;
            Ok(Display {
                sound: &mut sound,
                presenter,
                pads: if args.get_flag("no-gamepads") {
                    None
                } else {
                    Gamepads::new()
                        .inspect_err(|error| {
                            eprintln!(
                                "warning: gamepads unavailable, using keyboard only: {error}"
                            );
                        })
                        .ok()
                },
                playback: &mut playback,
                session: &mut session,
                budget,
            })
        })
    };
    if result.is_ok()
        && let Some(sound) = &sound
    {
        sound.report();
    }
    drop(sound);
    finish(result, session.close(&mut playback.host()))?;
    summary(
        playback.steps,
        playback.video.presentations(),
        playback.audio,
        playback.clock.current(),
    );
    println!("Display: {} frames presented", playback.draws);
    println!(
        "Timing: {} resyncs, {:.2} ms worst step lateness (including stalls)",
        playback.stalls,
        playback.worst_late.as_secs_f64() * 1000.0
    );
    Ok(())
}

struct Display<'a> {
    presenter: Presenter,
    sound: &'a mut Option<Sound>,
    pads: Option<Gamepads>,
    playback: &'a mut Playback,
    session: &'a mut LibretroSession,
    budget: Option<usize>,
}

impl Application for Display<'_> {
    fn key(&mut self, code: KeyCode, pressed: bool) {
        self.playback.input.key(code, pressed);
    }

    fn focus(&mut self, focused: bool) {
        self.playback.input.focus(focused);
    }

    fn advance(&mut self, now: Instant) -> AppResult<Option<Instant>> {
        if let Some(pads) = &mut self.pads {
            self.playback.input.set_pads(pads.sample());
        }
        let playback = &mut self.playback;
        let stalled = playback.clock.stalled(now);
        playback.stalls += usize::from(stalled);
        playback.worst_late = playback.worst_late.max(playback.clock.lateness(now));
        let mode = playback
            .clock
            .current()
            .ok_or("missing initial AV settings")?;
        let state = Sound::step(self.sound, self.session, playback.host(), mode, stalled)?;
        self.playback.video.check()?;
        self.playback.steps += 1;
        if state == Step::Shutdown || self.budget == Some(self.playback.steps) {
            return Ok(None);
        }
        let next = self
            .playback
            .clock
            .next_deadline(now)
            .ok_or("invalid frame deadline")?;
        Ok(Some(next))
    }

    fn draw(&mut self, window: &Window) -> AppResult<()> {
        let info = self
            .playback
            .clock
            .current()
            .ok_or("missing initial AV settings")?;
        if self.presenter.draw(
            window.inner_size().into(),
            &mut self.playback.video,
            info.geometry,
            || window.pre_present_notify(),
        )? {
            self.playback.draws += 1;
        }
        Ok(())
    }
}
