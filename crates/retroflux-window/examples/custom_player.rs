//! A single-threaded, silent Pulse viewer with its own controls and overlay.
//! No launcher, plugin, CLI parser or shared application code. With
//! `--features sdk-graphics`, use a direct renderer without changing the loop.
use std::error::Error;
use std::time::Instant;

use retroflux_core::{AudioSink, Button, SaveState, StereoSample};
use retroflux_input::{Bindings, LiveInput, PLAYERS};
use retroflux_player::{Command, Player, State};
use retroflux_pulse::Pulse;
use retroflux_sdk::{Content, NativeSession};
use retroflux_ui::{Color, Renderer, Ui, Viewport, column, spacer, text};
use retroflux_video::{FrameReceiver, Presenter, Scale};
use retroflux_window::{Action, Application, KeyCode, Window, run_ui};

struct Silent;
impl AudioSink for Silent {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}

#[cfg(all(
    feature = "sdk-graphics",
    any(target_os = "linux", target_os = "macos")
))]
type Video = retroflux_libretro::OffscreenVideo<retroflux_video::FramePublisher>;
#[cfg(not(all(
    feature = "sdk-graphics",
    any(target_os = "linux", target_os = "macos")
)))]
type Video = retroflux_video::FramePublisher;

struct Viewer<'a> {
    session: NativeSession<Pulse>,
    player: Player<retroflux_player::NoFeedback, Video>,
    input: LiveInput<KeyCode>,
    frames: FrameReceiver,
    presenter: Presenter,
    renderer: Option<Renderer>,
    ui: Ui,
    checkpoint: Option<Vec<u8>>,
    timeout: Option<Instant>,
    draws: &'a mut usize,
}

fn main() -> Result<(), Box<dyn Error>> {
    let smoke = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--smoke");
    let mut draws = 0;
    run_ui(
        Window::default_attributes().with_title("Pulse lab"),
        |window| {
            let session = NativeSession::<Pulse>::load(Content::None).map_err(|e| e.to_string())?;
            let presenter = Presenter::new(window, Scale::Fit)?;
            let (player, frames) = Player::new(Instant::now());
            #[cfg(all(
                feature = "sdk-graphics",
                any(target_os = "linux", target_os = "macos")
            ))]
            let player = {
                let mut player = player.map_video(Video::new);
                player
                    .video_sink_mut()
                    .connect_gpu(presenter.gpu_context(), smoke)
                    .map_err(|e| e.to_string())?;
                player
            };
            let mut player = player;
            if !player.configure(session.av_info()) {
                return Err("invalid Pulse mode".into());
            }
            let mut bindings: [Bindings<KeyCode>; PLAYERS] = Default::default();
            bindings[0].bind_key(Button::B, Some(KeyCode::ArrowLeft));
            Ok(Viewer {
                session,
                player,
                frames,
                presenter,
                input: LiveInput::new(bindings),
                renderer: None,
                ui: Ui::default(),
                checkpoint: None,
                timeout: smoke.then(|| Instant::now() + std::time::Duration::from_secs(10)),
                draws: &mut draws,
            })
        },
    )?;
    if smoke && draws < 8 {
        return Err("could not present eight frames".into());
    }
    Ok(())
}

impl Application for Viewer<'_> {
    fn focus(&mut self, focused: bool) {
        self.input.focus(focused);
    }

    fn key(&mut self, key: KeyCode, pressed: bool) {
        self.input.key(key, pressed);
        if !pressed {
            return;
        }
        let now = Instant::now();
        let mut silent = Silent;
        match key {
            KeyCode::Space if self.player.state() == State::Playing => {
                self.player.command(Command::Pause, now)
            }
            KeyCode::Space => self.player.command(Command::Resume, now),
            KeyCode::ArrowRight => self.player.command(Command::Advance, now),
            KeyCode::KeyS => {
                let mut host = self.player.host(&mut silent, &mut self.input);
                self.checkpoint = Some(
                    self.session
                        .capture_state(&mut host)
                        .expect("Pulse capture"),
                );
            }
            KeyCode::KeyL if let Some(bytes) = &self.checkpoint => {
                let mut host = self.player.host(&mut silent, &mut self.input);
                self.session
                    .restore_state(&mut host, bytes)
                    .expect("own Pulse state");
                self.player.command(Command::Resume, now);
            }
            _ => (),
        }
    }

    fn poll(&mut self, now: Instant) -> (Action, Option<Instant>) {
        if self
            .timeout
            .is_some_and(|end| *self.draws >= 8 || now >= end)
        {
            (Action::Exit, None)
        } else {
            (Action::Continue, self.timeout)
        }
    }

    fn redraw_deadline(&self) -> Option<Instant> {
        self.player.deadline()
    }

    fn draw(&mut self, window: &Window) -> Result<(), Box<dyn Error>> {
        let size = window.inner_size();
        let Some(viewport) = Viewport::new(size.width, size.height, 480.0, 1.0) else {
            return Ok(());
        };
        let tick = self.player.tick(
            Instant::now(),
            &mut self.session,
            &mut Silent,
            &mut self.input,
        )?;
        #[cfg(all(
            feature = "sdk-graphics",
            any(target_os = "linux", target_os = "macos")
        ))]
        if self.timeout.is_some()
            && tick.stepped
            && self.player.video_sink_mut().backend().is_none()
        {
            return Err("SDK smoke test fell back to software".into());
        }
        let panel: retroflux_ui::Element<'_, ()> = column([
            spacer(),
            text(
                "Space: pause    Right: step    Left: reverse    S/L: save/load",
                18.0,
            )
            .padding(12.0)
            .background(Color([21, 30, 55, 235])),
        ])
        .padding(12.0);
        let overlay = self.ui.layout(viewport, panel);
        let shown = self.presenter.draw_composite(
            size.into(),
            self.frames.latest(),
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| Renderer::new(device, format));
                renderer.render_to_view(
                    device,
                    queue,
                    view,
                    &mut self.ui,
                    &overlay,
                    wgpu::LoadOp::Load,
                )?;
                Ok(())
            },
            || window.pre_present_notify(),
        )?;
        if shown && tick.published {
            *self.draws += 1;
        }
        Ok(())
    }
}
