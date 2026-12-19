//! Layer menu overrides on top of CLI preferences without changing the CLI file.

use std::io;
use std::path::Path;

use retroflux_runtime::OptionFile;

use super::Choices;

const SYSTEM: &str = "system.";

pub struct MenuPreferences {
    pub frontend: Choices,
    pub frontend_defaults: Choices,
    pub core: Choices,
    defaults: Choices,
    file: OptionFile,
    game: Option<String>,
}

impl MenuPreferences {
    pub(super) fn open(
        file: OptionFile,
        content: Option<&Path>,
        defaults: Choices,
    ) -> io::Result<Self> {
        let game = content.map(std::path::absolute).transpose()?.map(|path| {
            let key = blake3::hash(path.as_os_str().as_encoded_bytes());
            format!("game.{key}.")
        });
        let mut frontend = fields(file.values(), SYSTEM, "frontend.");
        let mut overrides = fields(file.values(), SYSTEM, "core.");
        if let Some(scope) = &game {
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
        if let Some(game) = &self.game {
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
    use crate::options::Preferences;

    fn choice(value: &str) -> Choices {
        Choices::from([("mode.音".into(), value.into())])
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

    #[test]
    fn startup_keeps_cli_choices_separate_even_after_the_window_takes_the_menu() {
        let dir = tempfile::tempdir().unwrap();
        let file = || OptionFile::open(dir.path(), dir.path()).unwrap();
        file().commit(&choice("base")).unwrap();
        let load = |flags: &[&str], requested: Choices| {
            let args = crate::cli().get_matches_from(
                ["retroflux", "run", "--core", "example"]
                    .into_iter()
                    .chain(flags.iter().copied()),
            );
            Preferences::load(
                file(),
                Some(Path::new("game")),
                args.subcommand_matches("run").unwrap(),
                &requested,
            )
            .unwrap()
        };
        let flags = &["--game-menu"];
        let (mut prefs, _) = load(flags, Choices::new());
        let mut menu = prefs.menu.take().unwrap();
        menu.save(true, &choice("fit"), &choice("game")).unwrap();
        assert_eq!(prefs.cli.unwrap(), choice("base"));
        assert_eq!(load(flags, Choices::new()).1, choice("game"));
        let (mut prefs, effective) = load(flags, choice("requested"));
        assert_eq!(effective, choice("requested"));
        assert_eq!(prefs.menu.take().unwrap().defaults(), effective);
        assert_eq!(prefs.cli.unwrap(), effective);
        assert!(
            load(&["--game-menu", "--reset-options"], Choices::new())
                .1
                .is_empty()
        );
        for flags in [
            &[][..],
            &["--game-menu", "--record-input", "x"],
            &["--game-menu", "--replay-input", "x"],
        ] {
            let (prefs, effective) = load(flags, Choices::new());
            assert!(prefs.menu.is_none() && prefs.cli.is_none());
            assert_eq!(effective, choice("base"));
        }
    }
}
