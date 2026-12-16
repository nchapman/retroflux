use std::path::Path;
use std::time::Instant;

use retroflux_core::{Host, Session, Step};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_runtime::PlaybackClock;
use retroflux_video::{Presenter, Scale, SoftwareVideo};
use retroflux_window::{Application, Window};

use super::{AppResult, AudioCount, finish, summary};

#[derive(Default)]
struct Playback {
    video: SoftwareVideo,
    audio: AudioCount,
    input: ScriptedInput,
    clock: PlaybackClock,
    steps: usize,
    draws: usize,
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
    fullscreen: bool,
    scale: Scale,
) -> AppResult<()> {
    let mut playback = Playback::default();
    let mut session = core.start(&mut playback.host(), content, directories)?;
    // Keep ownership outside the event loop: even window/GPU initialization
    // failures must unload content and deinitialize with the live host.
    let result = if budget == Some(0) {
        Ok(())
    } else {
        retroflux_window::run(fullscreen, |window| {
            Ok(Display {
                presenter: Presenter::new(window, scale)?,
                playback: &mut playback,
                session: &mut session,
                budget,
            })
        })
    };
    finish(result, session.close(&mut playback.host()))?;
    summary(
        playback.steps,
        playback.video.presentations(),
        playback.audio,
        playback.clock.current(),
    );
    println!("Display: {} frames presented", playback.draws);
    Ok(())
}

struct Display<'a> {
    presenter: Presenter,
    playback: &'a mut Playback,
    session: &'a mut LibretroSession,
    budget: Option<usize>,
}

impl Application for Display<'_> {
    fn advance(&mut self, now: Instant) -> AppResult<Option<Instant>> {
        let state = self.session.step(&mut self.playback.host())?;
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
