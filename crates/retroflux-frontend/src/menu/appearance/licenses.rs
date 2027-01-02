//! Offline credits for the default bundle. RetroArch 64abd1eb menu_displaylist.c
//! shows the core-info license label; we also preserve the actual notices.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use retroflux_ui::clean::Document;
use serde::Deserialize;

use super::{CleanRow, Header, Hint, Icon, ListState, Message, Screen, Trailing};

const MIT: &str = include_str!("../../../../../LICENSE");
const CATALOG: &str = include_str!("../../../../../tools/core-catalog.json");
const RELEASES: &str = include_str!("../../../licenses/releases.json");

#[derive(Deserialize)]
struct Catalog {
    cores: BTreeMap<String, Core>,
}

#[derive(Deserialize)]
struct Core {
    default: bool,
    title: Option<String>,
    authors: Option<String>,
    license: String,
    repository: Option<String>,
}

type Files = BTreeMap<String, usize>;

#[derive(Deserialize)]
struct Project {
    revision: String,
    files: Files,
}

#[derive(Deserialize)]
struct Dependency {
    versions: Vec<String>,
    files: Files,
}

#[derive(Deserialize)]
struct Releases {
    versions: BTreeMap<String, BTreeMap<String, String>>,
    projects: BTreeMap<String, Project>,
    vendors: BTreeMap<String, Dependency>,
    texts: Vec<String>,
}

struct Entry {
    title: String,
    license: String,
    source: String,
    notice: String,
    files: Files,
}

impl Entry {
    fn app(title: &str, license: &str, source: &str, notice: &str) -> Self {
        Self {
            title: title.into(),
            license: license.into(),
            source: source.into(),
            notice: notice.into(),
            files: Files::new(),
        }
    }

    fn document(&self) -> Document {
        let mut text = format!(
            "{}\nSource: {}\n\n{}",
            self.license, self.source, self.notice
        );
        // Put the creators ahead of the standard terms.
        let mut files: Vec<_> = self.files.iter().collect();
        files.sort_by_key(|(name, _)| !name.contains("NOTICE"));
        let mut seen = BTreeSet::new();
        for (name, &index) in files {
            if seen.insert(index) {
                text.push_str(&format!("\n\n{name}\n\n{}", INDEX.texts[index]));
            }
        }
        Document::new(text)
    }
}

struct Index {
    main: Vec<Entry>,
    vendors: Vec<Entry>,
    texts: Vec<String>,
}

fn upstream(id: &str) -> &'static str {
    macro_rules! notices {
        ($($name:literal),+) => {
            match id {
                $($name => include_str!(concat!("../../../licenses/", $name, ".txt")),)+
                _ => panic!("missing notices for {id}"),
            }
        };
    }
    notices!(
        "a5200",
        "dolphin",
        "fbneo",
        "genesis_plus_gx",
        "handy",
        "mame2003_plus",
        "mednafen_ngp",
        "mednafen_pce",
        "mednafen_psx",
        "mednafen_saturn",
        "mednafen_vb",
        "mednafen_wswan",
        "melondsds",
        "neocd",
        "opera",
        "parallel_n64",
        "pcee2",
        "pcsx2",
        "picodrive",
        "pokemini",
        "ppsspp",
        "prosystem",
        "stella",
        "xemu"
    )
}

static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let catalog: Catalog = serde_json::from_str(CATALOG).expect("checked core catalog");
    let mut releases: Releases = serde_json::from_str(RELEASES).expect("checked core notices");
    let mut main = vec![Entry::app(
        "Retroflux",
        "MIT",
        "https://github.com/nchapman/retroflux",
        MIT,
    )];
    let gpl2 = releases.projects["retroflux_gb"].files["LICENSE"];
    let mut emulators = Vec::new();
    for (id, core) in catalog.cores.into_iter().filter(|(_, c)| c.default) {
        let mut entry = Entry::app(
            core.title.as_deref().expect("default core title"),
            &core.license,
            core.repository.as_deref().expect("default core source"),
            core.authors.as_deref().expect("default core authors"),
        );
        if let Some(versions) = releases.versions.get(&id) {
            for (target, version) in versions {
                entry.notice.push_str(&format!("\n{target}: {version}"));
            }
        }
        if let Some(project) = releases.projects.remove(&id) {
            entry
                .source
                .push_str(&format!("/tree/{}", project.revision));
            entry.files = project.files;
            // The dependency index exposes these packages as individual items.
            entry.files.remove("notices/DEPENDENCIES.txt");
        } else if id == "retroflux_pulse" {
            entry.notice.push_str("\n\n");
            entry.notice.push_str(MIT);
        } else {
            entry.notice.push_str("\n\n");
            entry.notice.push_str(upstream(&id));
            if core.license.starts_with("GPL-2.0") || core.license == "GPLv2" {
                entry
                    .files
                    .insert("GNU General Public License v2".into(), gpl2);
            }
        }
        emulators.push(entry);
    }
    emulators.sort_by_key(|e| e.title.to_lowercase());
    main.extend(emulators);
    main.extend([
        Entry::app(
            "ES-DE",
            "MIT",
            "https://gitlab.com/es-de/emulationstation-de",
            concat!(
                include_str!("../../../NOTICE"),
                "\n",
                include_str!("../../../../retroflux-library/NOTICE"),
                "\n",
                include_str!("../../../../retroflux-theme/NOTICE")
            ),
        ),
        Entry::app(
            "Geist",
            "OFL 1.1",
            "https://github.com/vercel/geist-font",
            include_str!("../../../../retroflux-ui/fonts/Geist-OFL.txt"),
        ),
        Entry::app(
            "Controllercons",
            "OFL 1.1",
            "https://github.com/controllercons/controllercons.github.io",
            include_str!(
                "../../../../retroflux-ui/src/clean/grid/assets/controllercons/LICENSE.txt"
            ),
        ),
        Entry::app(
            "Lucide",
            "ISC / MIT",
            "https://github.com/lucide-icons/lucide",
            include_str!("../../../../retroflux-ui/src/clean/icons/LUCIDE-LICENSE.txt"),
        ),
        Entry::app(
            "libretro core metadata",
            "MIT",
            "https://github.com/libretro/libretro-super",
            include_str!("../../../../../tools/LICENSE-libretro-super"),
        ),
    ]);
    let vendors = releases
        .vendors
        .into_iter()
        .map(|(title, package)| Entry {
            source: if title.starts_with("retroflux-") {
                "https://github.com/nchapman/retroflux-sdk".into()
            } else {
                format!("https://docs.rs/crate/{title}/latest/source/")
            },
            title,
            files: package.files,
            license: package.versions.join("\n"),
            notice: String::new(),
        })
        .collect();
    Index {
        main,
        vendors,
        texts: releases.texts,
    }
});

#[derive(Default)]
pub(in crate::menu) struct Licenses {
    main: ListState,
    vendors: Option<ListState>,
    reader: Option<(&'static Entry, Document)>,
}

impl Licenses {
    fn list(&mut self) -> (&mut ListState, &'static [Entry], usize) {
        if let Some(cursor) = &mut self.vendors {
            (cursor, &INDEX.vendors, INDEX.vendors.len())
        } else {
            (&mut self.main, &INDEX.main, INDEX.main.len() + 1)
        }
    }

    pub fn cursor(&mut self) -> &mut ListState {
        if let Some((_, doc)) = &mut self.reader {
            &mut doc.cursor
        } else {
            self.vendors.as_mut().unwrap_or(&mut self.main)
        }
    }

    pub fn swipe(&mut self, forward: bool) -> bool {
        if let Some((_, doc)) = &mut self.reader {
            return doc.cursor.navigate(if forward {
                super::Navigation::PageDown
            } else {
                super::Navigation::PageUp
            });
        }
        let (cursor, _, count) = self.list();
        super::super::swipe_list(cursor, count, forward)
    }

    pub fn source(&self) -> Option<&'static str> {
        Some(&self.reader.as_ref()?.0.source)
    }

    pub fn open(&mut self, index: usize) -> Option<()> {
        if self.reader.is_some() {
            return None;
        }
        let (cursor, entries, count) = self.list();
        if index >= count {
            return None;
        }
        cursor.select(index);
        if let Some(entry) = entries.get(index) {
            self.reader = Some((entry, entry.document()));
        } else {
            self.vendors = Some(ListState::default());
        }
        Some(())
    }

    pub fn back(&mut self) -> bool {
        self.reader.take().is_some() || self.vendors.take().is_some()
    }

    pub fn draw(&mut self, screen: &mut Screen<'_, Message>, header: Header<'_>, links: bool) {
        let back = Hint::new("B", "Back", Message::Back);
        if let Some((entry, doc)) = &mut self.reader {
            screen.credit_header(Header {
                title: &entry.title,
                icon: Icon::Info,
                ..header
            });
            let source = links.then_some(Message::OpenSource);
            screen.footer(
                "",
                [back]
                    .into_iter()
                    .chain(source.map(|m| Hint::new("A", "Source code", m))),
            );
            screen.document(doc, Message::NoticeBody, source);
            return;
        }
        let dependencies = self.vendors.is_some();
        let title = if dependencies {
            "Core dependencies"
        } else {
            "Licenses"
        };
        screen.header(Header {
            title,
            icon: Icon::Info,
            ..header
        });
        screen.footer("", [back, Hint::new("A", "Read", Message::Confirm)]);
        let (cursor, entries, count) = self.list();
        screen.list(cursor, count, |i| {
            let action = Message::License(i);
            let Some(entry) = entries.get(i) else {
                return CleanRow::new("Core dependencies", action).trailing(Trailing::Chevron);
            };
            let row = CleanRow::new(entry.title.as_str(), action);
            if dependencies {
                return row.trailing(Trailing::Chevron);
            }
            let label = entry.license.split(" (").next().unwrap();
            row.trailing(Trailing::Value(label.into()))
        });
    }
}

#[test]
fn offline_credits_identify_each_platforms_bundled_version() {
    let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
    let lock = include_str!("../../../../../tools/bundled-cores.lock");
    for row in lock.lines().skip(1) {
        let mut columns = row.split_ascii_whitespace();
        let target = columns.next().unwrap();
        let id = columns.next().unwrap();
        let version = columns.next().unwrap();
        let title = catalog.cores[id].title.as_ref().unwrap();
        let entry = INDEX.main.iter().find(|e| &e.title == title).unwrap();
        let label = format!("{target}: {version}");
        assert!(
            entry.notice.lines().any(|line| line == label),
            "{id}: {label}"
        );
    }
}
