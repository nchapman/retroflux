use std::sync::atomic::Ordering;

use retroflux_audio::Sound;
use retroflux_core::AvInfo;
use retroflux_libretro::{Directories, LibretroCore, LibretroSession};
use retroflux_runtime::{Claim, GameFiles};
use retroflux_video::FrameReceiver;

use super::super::{Launch, Resources};
use super::saves::{self, Saves};
use super::settings::Settings;
use super::{Actions, Discard, LiveInput, Playback, Player, log_launch, log_mode, run};

impl Playback {
    pub fn start_libretro(
        launch: Launch,
        resources: Resources,
        open: impl FnOnce() -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
        audio: impl Fn(AvInfo, u8) -> Option<Sound> + Send + 'static,
    ) -> std::io::Result<(Self, FrameReceiver)> {
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        let mut resources = resources;
        Self::worker(
            resources.prefer_rgb565,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            resources.native.take(),
            wake,
            move |mut player, worker| {
                let mut core = open()?;
                core.set_realtime(true);
                core.set_pacing(retroflux_libretro::Pacing::FrameStepping);
                let info = core.system_info().map_err(|e| e.to_string())?;
                let path = &launch.game.path;
                let files = resources
                    .files(&launch.game, &info.name)
                    .map_err(|e| format!("Opening saves: {e}"))?;
                // Cores can add their own files, such as memory cards, beside ours.
                let core_save = resources.folders.saves.join(&launch.game.system.id);
                std::fs::create_dir_all(&core_save).map_err(|e| format!("Opening saves: {e}"))?;
                let settings = Settings::open(
                    &info.name,
                    path,
                    &resources.folders,
                    resources.library.as_deref(),
                )
                .map_err(|e| format!("Opening preferences: {e}"))?;
                #[cfg(all(target_os = "linux", feature = "gpu"))]
                let video = settings.front.video;
                let mut input = LiveInput::new(Default::default());
                settings.front.apply_pads(&mut input);
                let mut session = core
                    .start_with_options(
                        &mut player.host(&mut Discard, &mut input),
                        Some(path),
                        Directories {
                            system: resources.system,
                            save: core_save,
                        },
                        settings.core.clone(),
                    )
                    .map_err(|e| e.to_string())?;
                log_launch("settings and core loaded");
                // Hold the game's name until everything is published below.
                let mut claim = None;
                let result = prepare(
                    &mut player,
                    &mut session,
                    &mut input,
                    settings,
                    &files,
                    &launch,
                    &mut claim,
                )
                .map_err(|e| e.to_string())
                .and_then(|menu| {
                    menu.ok_or_else(|| {
                        worker.controls.consent.store(true, Ordering::Release);
                        "These saves belong to another game with the same name".into()
                    })
                })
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

/// Returns None, before touching any save, if they belong to another game.
fn prepare(
    player: &mut Player,
    session: &mut LibretroSession,
    input: &mut LiveInput<()>,
    settings: Settings,
    files: &GameFiles,
    launch: &Launch,
    claim: &mut Option<Claim>,
) -> Result<Option<Actions>, Box<dyn std::error::Error>> {
    let mut discard = Discard;
    let mut host = player.host(&mut discard, input);
    for (port, device) in session.single_player_pads(host.input.max_users()) {
        session.set_controller(&mut host, port, device)?;
    }
    let content = saves::identify(session, &mut host)?;
    if let Some(content) = content {
        *claim = files.claim(content, launch.adopt)?;
        if claim.is_none() {
            return Ok(None);
        }
    }
    let saves = Saves::restore(files, content, launch.fresh, session, &mut host)?;
    if let Some(claim) = claim {
        claim.commit()?;
    }
    let menu = Actions::new(settings, saves, session, player)?;
    log_launch("saves ready");
    Ok(Some(menu))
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
        let system = retroflux_library::System::new(dir.path().into(), dir.path().into());
        let launch = Launch {
            game: retroflux_library::Game::new(dir.path().join("missing.chd"), system.into()),
            platform: crate::Platform::Desktop,
            fresh: false,
            adopt: false,
        };
        let (playback, mut frames) = Playback::start_libretro(
            launch,
            resources,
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
