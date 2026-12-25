use std::path::{Path, PathBuf};

use retroflux_frontend::preview::Preview;
use retroflux_libretro::{
    CoreError, Directories, FastForwardOverride, LibretroCore, LibretroSession, Pacing,
};
use retroflux_video::FrameReceiver;

use super::{
    Action, Discard, LiveInput, Menu, Playback, PlaybackVideo, Player, State, Status, log_mode,
    open_sound, run,
};

impl Playback {
    pub fn start_libretro(
        path: PathBuf,
        saves: &Path,
        open: impl FnOnce() -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        let root = saves.join("Libretro");
        let directories = Directories {
            system: root.join("system"),
            save: root.join("save"),
        };
        Self::worker(wake, move |mut player, worker| {
            let mut input = LiveInput::new(Default::default());
            let mut core = open()?;
            core.set_realtime(true);
            core.set_pacing(Pacing::FrameStepping); // Worker starts paused.
            // Let the loader handle full-path media without reading it for SDK save keys.
            let mut session = core
                .start(
                    &mut player.host(&mut Discard, &mut input),
                    Some(&path),
                    directories,
                )
                .map_err(|e| e.to_string())?;
            let mut discard = Discard;
            let mut host = player.host(&mut discard, &mut input);
            for (port, device) in session.single_player_pads(host.input.max_users()) {
                if let Err(error) = session.set_controller(&mut host, port, device) {
                    let _ = session.close(&mut host);
                    return Err(error.to_string());
                }
            }
            let name = session.core_name().to_owned();
            if let Some(mode) = player.mode() {
                log_mode(&name, session.core_version(), mode);
            }
            let result = run(
                worker,
                &name,
                &mut session,
                &mut player,
                &mut input,
                &mut LibretroMenu::default(),
                |mode| open_sound(mode, 100),
            );
            // Teardown needs the same host even after a failed step or reset.
            let closed = session.close(&mut player.host(&mut Discard, &mut input));
            result.and(closed.map_err(|e| e.to_string()))
        })
    }
}

#[derive(Default)]
struct LibretroMenu {
    muted: bool,
    fast: Option<FastForwardOverride>,
}

impl Menu<LibretroSession> for LibretroMenu {
    fn output_opened(&mut self, session: &mut LibretroSession, rate_hz: u32) {
        session.set_target_sample_rate(rate_hz);
    }

    fn refresh_speed(&mut self, session: &mut LibretroSession, paused: bool) -> bool {
        let visible = self.show_fast_forward();
        self.fast = session.fast_forward_override().filter(|r| r.fast_forward);
        session.set_pacing(if paused {
            Pacing::FrameStepping
        } else {
            Pacing::Normal
        });
        session.set_fast_forward_ratio(self.speed());
        visible != self.show_fast_forward()
    }

    fn speed(&self) -> Option<f32> {
        self.fast.map(|r| r.ratio.max(0.0))
    }

    fn audible(&self) -> bool {
        !self.muted && self.fast.is_none()
    }

    fn status(&mut self, paused: bool) -> Status {
        let mut status = Status::default();
        status.slot.preview = Preview::Unavailable;
        status.indicator = if paused {
            Some("Paused")
        } else if self.show_fast_forward() {
            Some("Fast forward")
        } else if self.muted {
            Some("Muted")
        } else {
            None
        };
        status
    }

    fn execute(
        &mut self,
        action: Action,
        session: &mut LibretroSession,
        player: &mut Player<impl PlaybackVideo>,
        input: &mut LiveInput<()>,
    ) -> Result<Status, CoreError> {
        if action == Action::Reset {
            session.reset(&mut player.host(&mut Discard, input))?;
        }
        Ok(self.notice(action, player.state() == State::Paused))
    }
}

impl LibretroMenu {
    fn show_fast_forward(&self) -> bool {
        self.fast.is_some_and(|r| r.notification)
    }

    fn notice(&mut self, action: Action, paused: bool) -> Status {
        let message = match action {
            Action::Quit => unreachable!("quit is queued as stop"),
            Action::Reset => "Reset",
            Action::Mute => {
                self.muted = !self.muted;
                if self.muted { "Muted" } else { "Unmuted" }
            }
            Action::Preview => "",
            Action::Save | Action::Load | Action::Slot(_) => "Save states unavailable",
            Action::ChangeDisc(_) => "Disc switching unavailable",
            Action::Edit(_) => "Settings unavailable",
            Action::EffectUnavailable => "Scanlines unavailable",
            Action::HoldFast(_) | Action::ToggleFast => "Fast forward unavailable",
        };
        Status {
            message: message.into(),
            ..self.status(paused)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn open_runs_on_worker_and_failure_wakes_for_join_before_content_access() {
        let dir = tempfile::tempdir().unwrap();
        let (opened, owner) = mpsc::channel();
        let (wake, wakes) = mpsc::channel();
        let (playback, mut frames) = Playback::start_libretro(
            dir.path().join("missing.chd"),
            dir.path(),
            move || {
                opened.send(thread::current().id()).unwrap();
                Err("GLES unavailable".into())
            },
            move || wake.send(thread::current().id()).unwrap(),
        )
        .unwrap();
        let worker = wakes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(worker, thread::current().id());
        assert_eq!(owner.try_recv().unwrap(), worker);
        assert!(playback.finished());
        assert!(frames.latest().is_none());
        assert_eq!(playback.join().unwrap_err(), "GLES unavailable");
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn core_speed_override_suppresses_audio_without_losing_user_mute() {
        let mut menu = LibretroMenu::default();
        assert!(menu.audible());
        menu.fast = Some(FastForwardOverride {
            fast_forward: true,
            ratio: 2.0,
            notification: true,
            inhibit_toggle: false,
        });
        assert_eq!(menu.speed(), Some(2.0));
        assert!(!menu.audible());
        assert_eq!(menu.status(false).indicator, Some("Fast forward"));
        assert_eq!(menu.notice(Action::Mute, true).indicator, Some("Paused"));
        menu.fast = None;
        assert_eq!(menu.status(false).indicator, Some("Muted"));
        assert!(!menu.audible());
        menu.notice(Action::Mute, false);
        assert!(menu.audible());
    }

    #[test]
    fn unavailable_actions_never_resume_or_claim_a_saved_state() {
        let mut menu = LibretroMenu::default();
        for action in [
            Action::Save,
            Action::Load,
            Action::Slot(true),
            Action::Edit(retroflux_frontend::settings::Edit::Restore),
        ] {
            let status = menu.notice(action, true);
            assert!(!status.loaded);
            assert_eq!(status.indicator, Some("Paused"));
            assert!(status.settings.is_none());
            assert!(matches!(status.slot.preview, Preview::Unavailable));
            assert!(status.message.contains("unavailable"));
        }
        assert!(menu.notice(Action::Preview, true).message.is_empty());
    }
}
