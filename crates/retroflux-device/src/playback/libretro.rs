use std::path::{Path, PathBuf};

use retroflux_audio::Sound;
use retroflux_core::AvInfo;
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_video::FrameReceiver;

use super::saves::Saves;
use super::settings::Settings;
use super::{Actions, Discard, LiveInput, Playback, Player, Worker, log_launch, log_mode, run};

impl Playback {
    pub fn start_libretro(
        path: PathBuf,
        saves: &Path,
        open: impl FnOnce() -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
        audio: impl Fn(AvInfo, u8) -> Option<Sound> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        let saves = saves.to_owned();
        Self::worker(wake, move |mut player, worker| {
            let mut core = open()?;
            core.set_realtime(true);
            let info = core.system_info().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&saves).map_err(|e| format!("Opening saves: {e}"))?;
            let settings = Settings::open(&info.name, &path, &saves)
                .map_err(|e| format!("Opening preferences: {e}"))?;
            let root = saves.join("Libretro");
            let saves = super::saves::storage(saves, &path)
                .map_err(|e| format!("Opening playlist saves: {e}"))?;
            let mut input = LiveInput::new(Default::default());
            settings.front.apply_pads(&mut input);
            let mut session = core
                .start_with_options(
                    &mut player.host(&mut Discard, &mut input),
                    Some(&path),
                    Directories {
                        system: root.join("system"),
                        save: root.join("save"),
                    },
                    settings.core.clone(),
                )
                .map_err(|e| e.to_string())?;
            log_launch("settings and core loaded");
            let result = play(
                worker,
                &mut player,
                &mut session,
                &mut input,
                settings,
                saves,
                audio,
            );
            // Teardown needs the same host even after a failed restore, step or reset.
            let closed = session.close(&mut player.host(&mut Discard, &mut input));
            result
                .map_err(|e| e.to_string())
                .and(closed.map_err(|e| e.to_string()))
        })
    }
}

fn play(
    worker: Worker<'_>,
    player: &mut Player,
    session: &mut LibretroSession,
    input: &mut LiveInput<()>,
    settings: Settings,
    directory: PathBuf,
    audio: impl Fn(AvInfo, u8) -> Option<Sound>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut discard = Discard;
    let mut host = player.host(&mut discard, input);
    for (port, device) in session.single_player_pads(host.input.max_users()) {
        session.set_controller(&mut host, port, device)?;
    }
    let saves = Saves::restore(&directory, session, &mut host)?;
    let mut menu = Actions::new(settings, directory, saves, session)?;
    log_launch("saves ready");
    let name = session.core_name().to_owned();
    if let Some(mode) = player.mode() {
        log_mode(&name, session.core_version(), mode);
    }
    // Keep Pulse's continuous test tone quiet.
    let volume = if name == "Pulse" { 10 } else { 100 };
    run(worker, &name, session, player, input, &mut menu, |mode| {
        audio(mode, volume)
    })?;
    menu.saves
        .checkpoint(session, &mut player.host(&mut Discard, input))
        .map_err(|e| format!("Saving {name}: {e:?}"))?;
    Ok(())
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
            |_, _| panic!("unexpected audio open"),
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
}
