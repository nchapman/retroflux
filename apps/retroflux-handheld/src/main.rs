//! One SDL host for Linux handhelds and the windowed Brick development profile.
mod display;
mod drivers;
mod host;
mod input;
#[cfg(all(test, feature = "parity"))]
mod parity;
mod power;
mod profile;
mod renderer;
mod session;
mod smoke;
mod standalone;
mod vulkan;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

type Storage = retroflux_handheld::Storage<Profile>;
use profile::{Device, Profile};
use retroflux_frontend::AppResult;

fn ready_marker(path: OsString) -> Option<PathBuf> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        eprintln!("RETROFLUX_READY must be an absolute file path");
        return None;
    }
    Some(path)
}

fn diagnostic(
    args: &[OsString],
    model: Option<&OsStr>,
    profile: Option<&OsStr>,
) -> AppResult<Option<(smoke::Mode, Option<Profile>)>> {
    let (flag, fullscreen) = match args {
        [flag] => (flag, false),
        [prefix, flag] if prefix == "--device" => (flag, true),
        _ => return Ok(None),
    };
    let mode = match flag.to_str() {
        Some("--smoke") if !fullscreen => smoke::Mode::Headless,
        Some("--probe") => smoke::Mode::Hardware,
        Some("--probe-offscreen") => smoke::Mode::Offscreen,
        Some("--probe-software") => smoke::Mode::Software,
        _ => return Ok(None),
    };
    let device = fullscreen
        .then(|| Profile::parse(model, profile))
        .transpose()?;
    Ok(Some((mode, device)))
}

fn main() -> AppResult<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let model = std::env::var_os("RETROFLUX_DEVICE");
    let profile = std::env::var_os("RETROFLUX_PROFILE");
    let session = if args.first().is_some_and(|arg| arg == "--device") {
        session::inherited()
    } else {
        None
    };
    if let Some((mode, device)) = diagnostic(&args, model.as_deref(), profile.as_deref())? {
        return smoke::run(mode, device, session);
    }
    let power = if session.is_some() {
        std::env::var_os("RETROFLUX_POWER_FD")
            .map(|fd| {
                fd.to_str()
                    .and_then(session::take_stream)
                    .ok_or("Invalid lifecycle stream")
            })
            .transpose()?
    } else {
        None
    };
    // Claim optional descriptors before SDL or workers can reuse their numbers.
    let battery = session.as_ref().and_then(|reader| {
        reader.identity.as_ref()?;
        session::take_stream(std::env::var("RETROFLUX_BATTERY_FD").ok()?.as_str())
    });
    let mut args = args.into_iter();
    let usage = "Usage: retroflux-handheld (--local SD_DIRECTORY | --lessui | --device) [--trusted-core LIBRARY EXT[,EXT...]] | --smoke | [--device] (--probe | --probe-offscreen | --probe-software)";
    let (storage, fullscreen, ready) = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--lessui") => {
            if std::env::var("LESSUI_DEVICE").as_deref() != Ok("brick") {
                return Err("This build requires a TrimUI Brick".into());
            }
            (retroflux_handheld::lessui(Profile::Brick)?, true, None)
        }
        Some("--device") => (
            Profile::parse(model.as_deref(), profile.as_deref())?
                .storage(std::env::var_os("RETROFLUX_STORAGE").as_deref())?,
            true,
            std::env::var_os("RETROFLUX_READY").and_then(ready_marker),
        ),
        Some("--local") => (
            Storage::local(Profile::Brick, Path::new(&args.next().ok_or(usage)?))?,
            false,
            None,
        ),
        _ => return Err(usage.into()),
    };
    let core = match args.next() {
        None => None,
        Some(flag) if flag == "--trusted-core" => {
            let path = args.next().ok_or(usage)?;
            let extensions = args
                .next()
                .and_then(|s| s.into_string().ok())
                .ok_or(usage)?;
            if args.next().is_some() {
                return Err(usage.into());
            }
            Some((PathBuf::from(path), extensions))
        }
        _ => return Err(usage.into()),
    };
    host::run(storage, fullscreen, ready, core, session, power, battery)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::{Catalog, Entry};

    #[test]
    fn only_explicit_device_probes_use_the_fullscreen_profile() -> AppResult<()> {
        use smoke::Mode;
        for (flag, mode) in [
            ("--probe", Mode::Hardware),
            ("--probe-software", Mode::Software),
            ("--probe-offscreen", Mode::Offscreen),
        ] {
            let args = ["--device".into(), flag.into()];
            assert!(diagnostic(&args, None, None).is_err());
            assert!(diagnostic(&args, Some(OsStr::new("unknown")), None).is_err());
            for (model, json, device) in [
                ("brick", None, Profile::Brick),
                (
                    "example",
                    Some(OsStr::new(profile::EXAMPLE)),
                    profile::example(),
                ),
            ] {
                let model = Some(OsStr::new(model));
                assert_eq!(diagnostic(&args, model, json)?, Some((mode, Some(device))));
                assert_eq!(diagnostic(&args[1..], model, json)?, Some((mode, None)));
            }
        }
        let smoke = ["--device".into(), "--smoke".into()];
        assert_eq!(diagnostic(&smoke[..1], None, None)?, None);
        assert_eq!(diagnostic(&smoke, None, None)?, None);
        assert_eq!(
            diagnostic(&smoke[1..], None, None)?,
            Some((Mode::Headless, None))
        );
        Ok(())
    }

    #[test]
    fn device_requires_a_known_model_and_an_absolute_card_root() {
        assert!(Profile::parse(None, None).is_err());
        assert!(Profile::parse(Some(OsStr::new("unknown")), None).is_err());
        assert!(Profile::Brick.storage(None).is_err());
        assert!(Profile::Brick.storage(Some(OsStr::new(""))).is_err());
        assert!(
            profile::example()
                .storage(Some(OsStr::new("card")))
                .is_err()
        );
    }

    #[test]
    fn supplied_profile_uses_the_shared_library_and_its_own_data_directory() -> AppResult<()> {
        let card = tempfile::tempdir()?;
        let root = card.path();
        let storage = profile::example().storage(Some(root.as_os_str()))?;
        assert_eq!(storage.device.display().size(), (800, 600));
        assert_eq!(storage.roms, root.join("ROMs"));
        assert_eq!(storage.saves, root.join("Saves/Retroflux"));
        assert_eq!(storage.data, root.join(".userdata/test-card/Retroflux"));
        assert!(storage.application([]).is_err());
        std::fs::create_dir_all(storage.roms.join("pulse"))?;
        std::fs::write(storage.roms.join("pulse/Pulse.pulse"), [0])?;
        let mut app = storage.application([])?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        assert!(!app.can_go_back());
        let launch = smoke::fixture_launch(
            &mut app,
            &mut smoke::Headless,
            storage.device.display().size(),
            deadline,
            std::thread::yield_now,
        )?;
        assert!(app.playable());
        assert!(app.can_go_back());
        assert_eq!(launch.platform, retroflux_frontend::Platform::Handheld);
        assert_eq!(launch.game.name, "Pulse");
        assert!(storage.saves.is_dir() && storage.data.is_dir());
        Ok(())
    }

    #[test]
    fn only_absolute_ready_markers_are_accepted() {
        assert_eq!(ready_marker("".into()), None);
        assert_eq!(ready_marker("ready".into()), None);
        assert_eq!(ready_marker("/run/ready".into()), Some("/run/ready".into()));
    }

    #[test]
    fn only_local_seeds_the_card() -> AppResult<()> {
        let card = tempfile::tempdir()?;
        let root = card.path();
        let device = Profile::Brick.storage(Some(root.as_os_str()))?;
        assert_eq!(device.device.display().size(), (1024, 768));
        assert_eq!(device.roms, root.join("ROMs"));
        assert_eq!(device.saves, root.join("Saves/Retroflux"));
        assert_eq!(device.data, root.join(".userdata/tg5040/Retroflux"));
        assert!(device.application([]).is_err());
        assert!(root.read_dir()?.next().is_none());

        std::fs::create_dir(&device.roms)?;
        drop(device.application([])?);
        assert!(device.roms.read_dir()?.next().is_none());
        assert!(device.saves.is_dir() && device.data.is_dir());
        let local = Storage::local(Profile::Brick, root)?;
        assert_eq!(std::fs::read(local.roms.join("pulse/Pulse.pulse"))?, [0]);
        Ok(())
    }

    #[test]
    fn complete_playlist_groups_individual_discs() -> AppResult<()> {
        let root = tempfile::tempdir()?;
        let storage = Storage::card(Profile::Brick, root.path())?;
        let system = storage.roms.join("psx");
        std::fs::create_dir_all(&system)?;
        std::fs::write(system.join("First.chd"), [])?;
        std::fs::write(system.join("Second.chd"), [])?;
        std::fs::write(system.join("Set.m3u"), "First.chd\nSecond.chd\n")?;

        let library = storage.library();
        let catalog = Catalog::new(library.root, library.options);
        let extensions = &["chd", "m3u"];
        let systems = catalog.read_root(extensions)?;
        let [Entry::Folder(folder)] = systems.as_slice() else {
            panic!("Expected only the PlayStation folder");
        };
        let entries = catalog.read_folder(folder, extensions)?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name()).collect();
        assert_eq!(names, ["Set"]);
        Ok(())
    }
}
