use std::path::PathBuf;

use retroflux_audio::Sound;
use retroflux_core::AvInfo;
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_video::FrameReceiver;

use super::super::Resources;
use super::saves::Saves;
use super::settings::Settings;
use super::{Actions, Discard, LiveInput, Playback, Player, log_launch, log_mode, run};

impl Playback {
    pub fn start_libretro(
        path: PathBuf,
        resources: Resources,
        fresh: bool,
        open: impl FnOnce() -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
        audio: impl Fn(AvInfo, u8) -> Option<Sound> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        Self::worker(
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            resources.native,
            wake,
            move |mut player, worker| {
                let mut core = open()?;
                core.set_realtime(true);
                core.set_pacing(retroflux_libretro::Pacing::FrameStepping);
                let info = core.system_info().map_err(|e| e.to_string())?;
                std::fs::create_dir_all(&resources.saves)
                    .map_err(|e| format!("Opening saves: {e}"))?;
                let settings = Settings::open(
                    &info.name,
                    &path,
                    &resources.saves,
                    resources.library.as_deref(),
                    resources.external_shader,
                )
                .map_err(|e| format!("Opening preferences: {e}"))?;
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                let video = settings.front.video;
                let saves = super::saves::save_directory(resources.saves, &path)
                    .map_err(|e| format!("Opening playlist saves: {e}"))?;
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u"))
                {
                    eprintln!("Playlist saves: {}", saves.display());
                }
                let mut input = LiveInput::new(Default::default());
                settings.front.apply_pads(&mut input);
                let mut session = core
                    .start_with_options(
                        &mut player.host(&mut Discard, &mut input),
                        Some(&path),
                        Directories {
                            system: resources.system,
                            save: resources.core_save,
                        },
                        settings.core.clone(),
                    )
                    .map_err(|e| e.to_string())?;
                log_launch("settings and core loaded");
                let result = prepare(
                    &mut player,
                    &mut session,
                    &mut input,
                    settings,
                    saves,
                    fresh,
                )
                .map_err(|e| e.to_string())
                .and_then(|mut menu| {
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    let offscreen = !session.presents_natively();
                    #[cfg(all(target_os = "macos", feature = "gpu"))]
                    let offscreen = true;
                    #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
                    if offscreen
                        && (session.uses_hardware() || resources.require_gpu)
                        && let Some(request) = resources.gpu
                    {
                        session
                            .connect_gpu(request()?, resources.require_gpu)
                            .map_err(|e| e.to_string())?;
                    }
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    if let Some(display) = &worker.controls.native {
                        display.connect(&mut session, video)?;
                        (worker.wake)();
                    }
                    let name = session.core_name().to_owned();
                    if let Some(mode) = player.mode() {
                        log_mode(&name, session.core_version(), mode);
                    }
                    run(
                        worker,
                        &name,
                        &mut session,
                        &mut player,
                        &mut input,
                        &mut menu,
                        |mode| audio(mode, 100),
                    )?;
                    // A cancelled Start Fresh must leave the previous resume intact.
                    Ok(if player.stats().steps == 0 {
                        Default::default()
                    } else {
                        menu.saves
                            .capture(&mut session, &mut player.host(&mut Discard, &mut input))
                    })
                });
                // Always tear down with the same host. Publish only after clean teardown.
                let closed = session.close(&mut player.host(&mut Discard, &mut input));
                let pending = result?;
                closed.map_err(|e| e.to_string())?;
                pending.commit()
            },
        )
    }
}

fn prepare(
    player: &mut Player,
    session: &mut LibretroSession,
    input: &mut LiveInput<()>,
    settings: Settings,
    directory: PathBuf,
    fresh: bool,
) -> Result<Actions, Box<dyn std::error::Error>> {
    let mut discard = Discard;
    let mut host = player.host(&mut discard, input);
    for (port, device) in session.single_player_pads(host.input.max_users()) {
        session.set_controller(&mut host, port, device)?;
    }
    let saves = Saves::restore(&directory, fresh, session, &mut host)?;
    let menu = Actions::new(settings, directory, saves, session)?;
    log_launch("saves ready");
    Ok(menu)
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
        let resources = Resources::from(dir.path());
        #[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
        let resources = resources.with_gpu_fallback(|| panic!("GPU requested before core startup"));
        let (playback, mut frames) = Playback::start_libretro(
            dir.path().join("missing.chd"),
            resources,
            false,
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
