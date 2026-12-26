//! Layer menu overrides on top of CLI preferences without changing the CLI file.

use std::io;
use std::path::Path;

use retroflux_runtime::OptionFile;

type Choices = std::collections::BTreeMap<String, String>;

const SYSTEM: &str = "system.";

pub struct MenuPreferences {
    pub frontend: Choices,
    pub frontend_defaults: Choices,
    pub core: Choices,
    defaults: Choices,
    file: OptionFile,
    game: Option<String>,
    legacy_game: Option<String>,
}

impl MenuPreferences {
    pub fn open(file: OptionFile, content: Option<&Path>, defaults: Choices) -> io::Result<Self> {
        let mut legacy_game = None;
        let game = if let Some(content) = content {
            let absolute = std::path::absolute(content)?;
            // Preferences can also be opened before content exists.
            let path = match absolute.canonicalize() {
                Ok(path) => path,
                Err(e) if e.kind() == io::ErrorKind::NotFound => absolute.clone(),
                Err(e) => return Err(e),
            };
            let scope = |path: &Path| {
                let key = blake3::hash(path.as_os_str().as_encoded_bytes());
                format!("game.{key}.")
            };
            if absolute != path {
                legacy_game = Some(scope(&absolute));
            }
            Some(scope(&path))
        } else {
            None
        };
        let mut frontend = fields(file.values(), SYSTEM, "frontend.");
        let mut overrides = fields(file.values(), SYSTEM, "core.");
        if let Some(scope) = &game {
            let scope = game_scope(file.values(), scope, legacy_game.as_deref());
            frontend.extend(fields(file.values(), scope, "frontend."));
            for key in fields(file.values(), scope, "core-default.").keys() {
                overrides.remove(key);
            }
            overrides.extend(fields(file.values(), scope, "core."));
        }
        let mut core = defaults.clone();
        core.extend(overrides);
        Ok(Self {
            frontend,
            frontend_defaults: Choices::new(),
            core,
            defaults,
            file,
            game,
            legacy_game,
        })
    }

    pub fn has_game(&self) -> bool {
        self.game.is_some()
    }

    pub fn defaults(&self) -> Choices {
        self.defaults.clone()
    }

    pub fn save(&mut self, for_game: bool, frontend: &Choices, core: &Choices) -> io::Result<()> {
        let mut values = self.file.values().clone();
        // Either replace this game's differences or promote them to the system.
        for game in self.game.iter().chain(&self.legacy_game) {
            values.retain(|key, _| !key.starts_with(game));
        }
        let mut inherited_frontend = self.frontend_defaults.clone();
        let mut inherited_core = self.defaults.clone();
        let scope = if for_game {
            let game = self.game.as_deref().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "game preferences require content",
                )
            })?;
            inherited_frontend.extend(fields(&values, SYSTEM, "frontend."));
            inherited_core.extend(fields(&values, SYSTEM, "core."));
            // Restore Defaults can drop an explicit system choice altogether.
            // Mask it without pinning the core's currently advertised default.
            for key in inherited_core.keys() {
                if !core.contains_key(key) && !self.defaults.contains_key(key) {
                    values.insert(format!("{game}core-default.{key}"), String::new());
                }
            }
            game
        } else {
            values.retain(|key, _| !key.starts_with(SYSTEM));
            SYSTEM
        };
        // An external shader hides scanlines. Keep each scope's own choice,
        // even when promoting the game's other settings to the system.
        if !frontend.contains_key("scanlines") {
            let saved = self.file.values();
            if let Some(game) = &self.game {
                let source = game_scope(saved, game, self.legacy_game.as_deref());
                if let Some(value) = saved.get(&format!("{source}frontend.scanlines")) {
                    values.insert(format!("{game}frontend.scanlines"), value.clone());
                }
            }
            let system = format!("{SYSTEM}frontend.scanlines");
            if let Some(value) = saved.get(&system) {
                values.insert(system, value.clone());
            }
        }
        // A controller map is a unit: overlaying a partial permutation on a
        // later system remap can assign one button to two different actions.
        let changed_groups: std::collections::BTreeSet<_> = frontend
            .iter()
            .filter(|(key, value)| inherited_frontend.get(*key) != Some(*value))
            .filter_map(|(key, _)| key.split_once('.').map(|(group, _)| group))
            .collect();
        for (namespace, current, inherited) in [
            ("frontend", frontend, &inherited_frontend),
            ("core", core, &inherited_core),
        ] {
            for (key, value) in current {
                if inherited.get(key) != Some(value)
                    || (namespace == "frontend"
                        && key
                            .split_once('.')
                            .is_some_and(|(group, _)| changed_groups.contains(group)))
                {
                    values.insert(format!("{scope}{namespace}.{key}"), value.clone());
                }
            }
        }
        self.file.save(values)?;
        self.frontend.clone_from(frontend);
        self.core.clone_from(core);
        Ok(())
    }
}

// Prefer the resolved key as a unit. An old spelling is a fallback,
// never a second layer of overrides on top of a newer save.
fn game_scope<'a>(values: &Choices, game: &'a str, legacy: Option<&'a str>) -> &'a str {
    match legacy {
        Some(old) if !values.keys().any(|key| key.starts_with(game)) => old,
        _ => game,
    }
}

fn fields(values: &Choices, scope: &str, namespace: &str) -> Choices {
    let prefix = format!("{scope}{namespace}");
    values
        .iter()
        .filter_map(|(key, value)| Some((key.strip_prefix(&prefix)?.to_owned(), value.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(value: &str) -> Choices {
        Choices::from([("mode.音".into(), value.into())])
    }

    #[test]
    fn game_keys_follow_resolved_content_across_path_spellings() {
        let dir = tempfile::tempdir().unwrap();
        let cli = OptionFile::open(dir.path(), dir.path()).unwrap();
        let open = |path: &Path| {
            MenuPreferences::open(cli.open_menu().unwrap(), Some(path), Choices::new()).unwrap()
        };
        let path = dir.path().join("game.rom");
        std::fs::write(&path, b"game").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let alternate = dir.path().join("sub/../game.rom");
        open(&alternate)
            .save(true, &choice("wide"), &choice("fast"))
            .unwrap();
        assert_eq!(open(&path).core, choice("fast"));
        #[cfg(unix)]
        {
            let link = dir.path().join("alias.rom");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert_eq!(open(&link).frontend, choice("wide"));
        }
        let other = dir.path().join("sub/game.rom");
        std::fs::write(&other, b"game").unwrap();
        assert!(open(&other).core.is_empty());
    }

    #[test]
    fn saving_from_an_old_spelling_migrates_its_game_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let cli = OptionFile::open(dir.path(), dir.path()).unwrap();
        let open = |path: &Path| {
            MenuPreferences::open(cli.open_menu().unwrap(), Some(path), Choices::new()).unwrap()
        };
        let path = dir.path().join("game.rom");
        let alternate = dir.path().join("sub/../game.rom");
        // Missing content uses the original absolute (unresolved) key.
        let scanlines = Choices::from([("scanlines".into(), "true".into())]);
        open(&alternate)
            .save(true, &scanlines, &choice("fast"))
            .unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(&path, b"game").unwrap();
        let mut prefs = open(&alternate);
        assert_eq!(prefs.core, choice("fast"));
        prefs.save(true, &Choices::new(), &choice("slow")).unwrap();
        let migrated = open(&path);
        assert_eq!(migrated.core, choice("slow"));
        assert_eq!(migrated.frontend, scanlines);
        assert_eq!(cli.open_menu().unwrap().values().len(), 2);
    }

    #[test]
    fn sequential_saves_layer_differences_and_promote_only_the_current_game() {
        let dir = tempfile::tempdir().unwrap();
        let cli = OptionFile::open(dir.path(), dir.path()).unwrap();
        let open = |game: Option<&str>| {
            MenuPreferences::open(
                cli.open_menu().unwrap(),
                game.map(Path::new),
                Choices::new(),
            )
            .unwrap()
        };
        let mut system = open(None);
        assert!(!system.has_game());
        assert!(system.save(true, &choice("a"), &choice("b")).is_err());
        system.save(false, &choice("fit"), &choice("slow")).unwrap();
        let mut first = open(Some("missing/a.rom"));
        assert!(first.has_game());
        first.save(true, &choice("fit"), &choice("fast")).unwrap();
        let mut second = open(Some("other/a.rom"));
        assert_eq!(second.core, choice("slow"));
        second.save(true, &choice("wide"), &choice("slow")).unwrap();
        second
            .save(false, &choice("wide"), &choice("medium"))
            .unwrap();
        let mut first = open(Some("missing/a.rom"));
        assert_eq!(first.frontend, choice("wide"));
        assert_eq!(first.core, choice("fast"));
        first.save(false, &choice("fit"), &choice("fast")).unwrap();
        assert_eq!(open(Some("other/a.rom")).frontend, choice("fit"));
        assert_eq!(open(None).core, choice("fast"));
        assert!(
            OptionFile::open(dir.path(), dir.path())
                .unwrap()
                .values()
                .is_empty()
        );
    }

    #[test]
    fn game_defaults_can_mask_system_choices_without_pinning_core_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let cli = OptionFile::open(dir.path(), dir.path()).unwrap();
        let open = |content| {
            MenuPreferences::open(cli.open_menu().unwrap(), content, Choices::new()).unwrap()
        };
        let game = Some(Path::new("missing.rom"));
        let mut prefs = open(game);
        prefs
            .save(false, &Choices::new(), &choice("system"))
            .unwrap();
        prefs.save(true, &Choices::new(), &choice("game")).unwrap();
        let defaults = prefs.defaults();
        assert_eq!(open(game).core, choice("game"));
        prefs.save(true, &Choices::new(), &defaults).unwrap();
        assert!(open(game).core.is_empty());
        assert_eq!(open(None).core, choice("system"));
        prefs.save(false, &Choices::new(), &defaults).unwrap();
        assert!(open(None).core.is_empty());
        assert!(prefs.file.values().is_empty());
    }
}
