//! Time an unattended cold start through the normal session and presentation loop.
use std::path::Path;
use std::time::{Duration, Instant};

use retroflux_device::Game;
use retroflux_frontend::{AppResult, Launch};
use retroflux_handheld::{Action, Session, Storage};
use retroflux_input::{Button, Pad};
use retroflux_libretro::bundled_core;

use super::{Device, Mode, sdl};

fn prepare(device: Device, root: &Path, source: &Path) -> AppResult<Storage<Device>> {
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Preserve the source system for ambiguous extensions such as ZIP and BIN.
    // A CUE cannot be benchmarked by copying just one file.
    let folder = source
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let system = match ext.as_str() {
        "cue" => return Err("Use a single-file benchmark image".into()),
        "sfc" | "smc" | "swc" | "fig" | "bs" | "st" => "snes",
        "gen" | "md" => "genesis",
        "sms" => "mastersystem",
        "gg" => "gamegear",
        "chd" => "psx",
        "bin" | "zip" => &folder,
        _ => &ext,
    };
    if bundled_core(system, &ext).is_none() || !source.is_file() {
        return Err(
            "Expected a supported game file (put ZIP or BIN under its system folder)".into(),
        );
    }
    // No Pulse seeding, user settings, prior history or adjacent saves.
    let storage = Storage::card(device, root);
    std::fs::create_dir(&storage.roms)?;
    let system = storage.roms.join(system);
    std::fs::create_dir(&system)?;
    std::fs::copy(source, system.join(format!("Bench.{ext}")))?;
    Ok(storage)
}

pub fn run(device: Device, source: &Path) -> AppResult<()> {
    let temp = tempfile::tempdir()?;
    let storage = prepare(device, temp.path(), source)?;
    super::run(storage, Mode::Bench)
}

pub enum Trial {
    Library(Instant),
    Running(Instant),
}

impl Trial {
    pub fn new() -> Self {
        Self::Library(Instant::now() + Duration::from_secs(10))
    }

    pub fn complete(
        &mut self,
        host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
        video: &mut sdl::Video,
    ) -> AppResult<bool> {
        for _ in 0..128 {
            let Some(event) = video.poll() else { break };
            match event {
                sdl::Event::Quit | sdl::Event::Key(_, true) => {
                    return Err("Benchmark interrupted".into());
                }
                // SDL can queue loss and regain together at initialization.
                sdl::Event::Focus(focused) => host.focused = focused,
                sdl::Event::Expose => host.dirty = true,
                _ => (),
            }
        }
        if !host.focused {
            return Err("Benchmark lost focus".into());
        }
        match *self {
            Self::Library(deadline) => {
                if Instant::now() >= deadline {
                    return Err("Benchmark library timed out".into());
                }
                if retroflux_handheld::fixture_ready(&mut host.app) {
                    // Confirm the sole game, never drive gameplay.
                    let mut pad = Pad::default();
                    pad.buttons[Button::A as usize] = true;
                    host.handle(Action::Pad(pad));
                    host.handle(Action::Pad(Pad::default()));
                    if !host.app.playing() {
                        return Err("Benchmark launch failed".into());
                    }
                    video.profile();
                    *self = Self::Running(Instant::now() + Duration::from_secs(20));
                }
                Ok(false)
            }
            Self::Running(deadline) => {
                if !host.app.playing() {
                    return Err("Benchmark game stopped early".into());
                }
                Ok(Instant::now() >= deadline)
            }
        }
    }
}

// Keep per-frame logging and allocations off the rendering path.
pub struct Timing {
    samples: Vec<[u32; 5]>,
    previous: Option<Instant>,
}

impl Timing {
    pub fn new() -> Self {
        Self {
            samples: Vec::with_capacity(2048),
            previous: None,
        }
    }

    pub fn record(&mut self, start: Instant, drawn: Instant, converted: Instant, end: Instant) {
        let Some(previous) = self.previous.replace(end) else {
            return;
        };
        if self.samples.len() < self.samples.capacity() {
            self.samples.push(
                [
                    drawn - start,
                    converted - drawn,
                    end - converted,
                    end - start,
                    end - previous,
                ]
                .map(|d| d.as_micros() as u32),
            );
        }
    }

    pub fn report(mut self) {
        let n = self.samples.len();
        if n == 0 {
            return;
        }
        eprintln!("Video: {n} intervals, times in us (median/p95/p99)");
        for (index, label) in ["draw", "convert", "flip", "total", "interval"]
            .iter()
            .enumerate()
        {
            self.samples.sort_unstable_by_key(|s| s[index]);
            let [median, p95, p99] = [50, 95, 99].map(|p| self.samples[n * p / 100][index]);
            eprintln!("Video {label}: {median}/{p95}/{p99}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_card_contains_only_the_requested_copy() {
        let source = tempfile::tempdir().unwrap();
        let device = Device::lessui("miyoominiplus").unwrap();
        for (ext, folder) in [
            ("gb", "gb"),
            ("gbc", "gbc"),
            ("pulse", "pulse"),
            ("smc", "snes"),
            ("md", "genesis"),
            ("chd", "psx"),
        ] {
            let path = source
                .path()
                .join(format!("Example.{}", ext.to_ascii_uppercase()));
            std::fs::write(&path, [42]).unwrap();
            std::fs::write(path.with_extension("sav"), [77]).unwrap();
            let root = tempfile::tempdir().unwrap();
            let storage = prepare(device, root.path(), &path).unwrap();
            assert_eq!(storage.roms.read_dir().unwrap().count(), 1);
            let system = storage.roms.join(folder);
            assert_eq!(system.read_dir().unwrap().count(), 1);
            assert_eq!(
                std::fs::read(system.join(format!("Bench.{ext}"))).unwrap(),
                [42]
            );
            assert!(storage.saves.starts_with(root.path()));
            assert!(storage.data.starts_with(root.path()));
            assert!(!storage.saves.exists());
        }
    }

    #[test]
    fn ambiguous_images_keep_their_system() {
        let source = tempfile::tempdir().unwrap();
        let device = Device::lessui("miyoominiplus").unwrap();
        for (system, ext) in [("psx", "bin"), ("megadrive", "bin"), ("gb", "zip")] {
            let folder = source.path().join(system);
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join(format!("Example.{ext}"));
            std::fs::write(&path, [42]).unwrap();
            let root = tempfile::tempdir().unwrap();
            let storage = prepare(device, root.path(), &path).unwrap();
            assert!(
                storage
                    .roms
                    .join(system)
                    .join(format!("Bench.{ext}"))
                    .is_file()
            );
        }
    }

    #[test]
    fn invalid_source_does_not_start_a_library() {
        let root = tempfile::tempdir().unwrap();
        let device = Device::lessui("miyoominiplus").unwrap();
        for name in ["missing.gb", "other.zip"] {
            let path = root.path().join(name);
            if name == "other.zip" {
                std::fs::write(&path, [0]).unwrap();
            }
            assert!(prepare(device, root.path(), &path).is_err());
        }
        assert!(!root.path().join("ROMs").exists());
    }
}
