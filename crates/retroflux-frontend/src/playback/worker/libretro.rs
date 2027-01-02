use std::path::Path;
use std::sync::atomic::Ordering;

use retroflux_audio::Sound;
use retroflux_core::AvInfo;
use retroflux_libretro::{CoreError, Directories, LibretroCore, LibretroSession};
use retroflux_runtime::{BatteryId, Claim, GameFiles};
use retroflux_video::FrameReceiver;

use super::super::{Launch, Resources};
use super::saves::{self, Saves};
use super::settings::Settings;
use super::states::{self, DiscMemory};
use super::{Actions, Discard, LiveInput, Playback, Player, log_launch, log_mode, run};

// ProSystem 8a88014, core/ProSystem.c:61-65,259-308: ordinary states don't
// restore the cartridge mapping. Boot directly into the cartridge on every
// launch so neither automatic nor manual states can start inside the BIOS.
fn system_override(
    name: &str,
    version: &str,
    save: &Path,
) -> std::io::Result<Option<tempfile::TempDir>> {
    if name != "ProSystem" || !version.starts_with("1.3e") {
        return Ok(None);
    }
    let empty = tempfile::tempdir_in(save)?;
    // core/libretro.c:474,583-585 appends the filename in a fixed buffer.
    let path = empty.path().canonicalize()?;
    if path.as_os_str().len() + "/7800 BIOS (U).rom".len() >= 512 {
        return Err(std::io::Error::other("System path too long for ProSystem"));
    }
    Ok(Some(empty))
}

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
                std::fs::create_dir_all(files.core_folder())
                    .map_err(|e| format!("Opening saves: {e}"))?;
                // Read this first, since loading a game can already update them.
                let battery = files.battery_id();
                let discs = DiscMemory::open(&files, &mut core, launch.fresh);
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
                let system = system_override(&info.name, &info.version, files.core_folder())
                    .map_err(|e| format!("Preparing system directory: {e}"))?;
                let cartridge =
                    crate::emulators::prepare_cartridge(&info, path, files.core_folder())
                        .map_err(|e| format!("Preparing cartridge: {e}"))?;
                let mut session = core
                    .start_with_options(
                        &mut player.host(&mut Discard, &mut input),
                        Some(cartridge.as_ref().map_or(path, |(_, raw)| raw)),
                        Directories {
                            system: system
                                .as_ref()
                                .map_or(resources.system, |dir| dir.path().to_owned()),
                            save: files.core_folder().to_owned(),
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
                    &files,
                    battery,
                    &launch,
                    &mut claim,
                )
                .map_err(|e| e.to_string())
                .and_then(|saves| {
                    saves.ok_or_else(|| {
                        worker.controls.consent.store(true, Ordering::Release);
                        "These saves belong to another game with the same name".into()
                    })
                })
                .and_then(|mut saves| {
                    discs.verify(&mut session).map_err(|e| e.to_string())?;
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
                    if resources.resume_paused {
                        states::resume_paused(&mut saves, &mut session, &mut player, &mut input)?;
                    }
                    #[cfg(all(target_os = "linux", feature = "gpu"))]
                    if let Some(display) = &worker.controls.native {
                        if resources.resume_paused {
                            display.invalidate();
                        }
                        display.connect(&mut session, video)?;
                        (worker.wake)();
                    }
                    if !resources.resume_paused
                        && states::resume(&mut saves, &mut session, &mut player, &mut input)?
                    {
                        #[cfg(all(target_os = "linux", feature = "gpu"))]
                        if let Some(display) = &worker.controls.native {
                            display.invalidate();
                        }
                        log_launch("resumed");
                    }
                    let mut menu = Actions::new(settings, saves, discs, &mut session, &player)
                        .map_err(|e| e.to_string())?;
                    if resources.resume_paused {
                        worker.controls.state.lock().unwrap().cold_ready = true;
                        worker.controls.publish(menu.status(true));
                        log_launch("cold resume paused");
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
                    if player.stats().steps == 0 {
                        return Ok(Default::default());
                    }
                    let mut discard = Discard;
                    let host = &mut player.host(&mut discard, &mut input);
                    let mut pending = menu.saves.capture(&mut session, host);
                    pending.capture_resume(&mut session, host);
                    // After the captures: a failure here must not lose them.
                    match menu.discs.save(&mut session) {
                        Ok(()) | Err(CoreError::Ended) => (),
                        Err(error) => {
                            retroflux_core::log!("warning: remembering the disc: {error}")
                        }
                    }
                    Ok(pending)
                });
                // Always tear down with the same host. Publish only after clean teardown.
                let closed = session.close(&mut player.host(&mut Discard, &mut input));
                let pending = result?;
                closed.map_err(|e| e.to_string())?;
                // A second shutdown at the boot menu reuses the validated
                // state without recapturing or changing the battery image.
                let saved =
                    pending.has_resume() || (resources.resume_paused && player.stats().steps == 0);
                pending.commit()?;
                worker.controls.resume_saved.store(saved, Ordering::Release);
                Ok(())
            },
        )
    }
}

/// Returns None, before touching any save, if they belong to another game.
fn prepare(
    player: &mut Player,
    session: &mut LibretroSession,
    input: &mut LiveInput<()>,
    files: &GameFiles,
    battery: std::io::Result<BatteryId>,
    launch: &Launch,
    claim: &mut Option<Claim>,
) -> Result<Option<Saves>, Box<dyn std::error::Error>> {
    let mut discard = Discard;
    let mut host = player.host(&mut discard, input);
    for (port, device) in session.single_player_pads(host.input.max_users()) {
        session.set_controller(&mut host, port, device)?;
    }
    let content = saves::identify(files, &launch.game.path, session, &mut host)?;
    if let Some(content) = content {
        *claim = files.claim(content, launch.adopt)?;
        if claim.is_none() {
            return Ok(None);
        }
    }
    let saves = Saves::restore(files, content, launch.fresh, battery, session, &mut host)?;
    if let Some(claim) = claim {
        claim.commit()?;
    }
    log_launch("saves ready");
    Ok(Some(saves))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn prosystem_starts_with_the_cartridge_mapped_even_when_firmware_is_installed() {
        let root = tempfile::tempdir().unwrap();
        for region in ["U", "E"] {
            std::fs::write(root.path().join(format!("7800 BIOS ({region}).rom")), [42]).unwrap();
        }
        for version in ["1.3e", "1.3e 8a88014", "1.3e8a88014"] {
            let system = system_override("ProSystem", version, root.path())
                .unwrap()
                .unwrap();
            assert_eq!(system.path().read_dir().unwrap().count(), 0);
        }
        assert_eq!(root.path().read_dir().unwrap().count(), 2);
        for (name, version) in [("ProSystem", "1.3f"), ("Other", "1.3e")] {
            assert!(
                system_override(name, version, root.path())
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn prosystem_rejects_paths_that_cannot_fit_the_bios_filename() {
        let root = tempfile::tempdir().unwrap();
        let component = "x".repeat(170);
        let save = root
            .path()
            .join(&component)
            .join(&component)
            .join(&component);
        std::fs::create_dir_all(&save).unwrap();
        let error = system_override("ProSystem", "1.3e", &save).unwrap_err();
        assert!(error.to_string().contains("too long"));
        assert_eq!(save.read_dir().unwrap().count(), 0);
    }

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
