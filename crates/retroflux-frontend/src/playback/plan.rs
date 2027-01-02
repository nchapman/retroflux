//! Bind a launch request to one authorized selection before handing it to the worker.
use super::{Game, Launch, LibretroCore, Path, Resources};
use crate::emulators::{Resolver, SelectedCore};

pub struct LaunchPlan {
    launch: Launch,
    selected: SelectedCore,
    resources: Resources,
}

impl Resolver {
    /// Resolve the game and freeze storage and option identity together. No native
    /// library is opened until the host supplies its authorized worker callback.
    pub fn plan(&self, launch: Launch) -> Result<LaunchPlan, String> {
        let selected = self.resolve(&launch.game)?;
        let resources = Resources::from(&selected);
        Ok(LaunchPlan {
            launch,
            selected,
            resources,
        })
    }
}

impl LaunchPlan {
    pub(crate) fn resume_paused(mut self) -> Self {
        self.resources.resume_paused = true;
        self
    }

    /// Keep RGB565 software frames packed from the first submission for a
    /// presenter that can consume them directly. The default is RGBA.
    pub fn prefer_rgb565(mut self) -> Self {
        self.resources = self.resources.prefer_rgb565();
        self
    }

    #[cfg(feature = "device-audio")]
    pub fn start(
        self,
        open: impl FnOnce(&Path) -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Game, String> {
        self.start_with_audio(open, wake, super::worker::open_sound)
    }

    pub fn start_with_audio(
        self,
        open: impl FnOnce(&Path) -> Result<LibretroCore, String> + Send + 'static,
        wake: impl Fn() + Send + 'static,
        audio: impl Fn(retroflux_core::AvInfo, u8) -> Option<retroflux_audio::Sound> + Send + 'static,
    ) -> Result<Game, String> {
        Game::start_libretro_with_audio(
            self.launch,
            self.resources,
            move || self.selected.open_with(open),
            wake,
            audio,
        )
    }
}

#[cfg(all(any(target_os = "linux", target_os = "macos"), feature = "gpu"))]
impl LaunchPlan {
    #[cfg(target_os = "linux")]
    pub fn with_native(mut self, display: &super::NativeDisplay) -> Self {
        self.resources = self.resources.with_native(display);
        self
    }

    pub fn with_gpu_fallback(
        mut self,
        request: impl FnOnce() -> Result<super::GpuContext, String> + Send + 'static,
    ) -> Self {
        self.resources = self.resources.with_gpu_fallback(request);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Platform, environment::Root};
    use retroflux_library::System;
    use std::fs;

    #[test]
    fn plans_preserve_intent_and_layout_without_opening_cores_or_requiring_bios() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::open(temp.path()).unwrap();
        let base = root.path();
        let saves = base.join("Saves");
        let roms = base.join("ROMs");
        let cores = base.join("Cores");
        fs::create_dir_all(roms.join("gb")).unwrap();
        fs::create_dir_all(&cores).unwrap();
        let library = cores.join(format!(
            "retroflux_gb_libretro{}",
            std::env::consts::DLL_SUFFIX
        ));
        for path in [
            library.clone(),
            cores.join("libretroflux_gb_libretro.so"),
            cores.join("retroflux_gb_libretro.so"),
        ] {
            fs::write(path, []).unwrap();
        }
        let resolvers = [
            Resolver::new(&root, base.join("unused")).unwrap(),
            Resolver::package(&cores, base),
            Resolver::beside_executable(&base.join("host"), &roms, base, None),
        ];
        for (index, resolver) in resolvers.iter().enumerate() {
            for fresh in [false, true] {
                let system = System::new(roms.join("gb"), base.join("data"));
                let path = system.root.join("Game.gb");
                let game = retroflux_library::Game::new(path.clone(), system.into());
                let plan = resolver
                    .plan(Launch {
                        game,
                        fresh,
                        adopt: false,
                        platform: Platform::Desktop,
                    })
                    .unwrap();
                assert_eq!(plan.launch.fresh, fresh);
                assert_eq!(plan.launch.game.path, path);
                assert_eq!(plan.resources.folders.saves, saves);
                assert_eq!(plan.resources.emulator.as_deref(), Some("retroflux_gb"));
                if index == 0 {
                    assert_eq!(plan.resources.library.as_ref(), Some(&library));
                    assert_eq!(plan.resources.system, base.join("BIOS"));
                } else {
                    assert!(plan.resources.library.is_none());
                    assert_eq!(plan.resources.system, base.join("Libretro/system"));
                }
            }
        }
        // Player-visible folders, but options that survive an app update.
        let installed =
            Resolver::installed(&crate::emulators::InstalledCores::Package(cores), &root).unwrap();
        let system = System::new(roms.join("gb"), base.join("data"));
        let game = retroflux_library::Game::new(system.root.join("Game.gb"), system.into());
        let plan = installed
            .plan(Launch {
                game,
                fresh: false,
                adopt: false,
                platform: Platform::Android,
            })
            .unwrap();
        assert!(plan.resources.library.is_none());
        assert_eq!(plan.resources.system, base.join("BIOS"));
        assert_eq!(plan.resources.folders.saves, saves);
        assert!(!saves.exists());
    }
}
