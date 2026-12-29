//! Like ES-DE 0b2897d GuiMenu::openUIOptions, display manifest names, but
//! identify installations by directory. Never resolve paths from preferences.
use super::{Options, Storage, preference, read, save};
use retroflux_theme::Theme;
use std::collections::BinaryHeap;
use std::fs;
use std::path::{Path, PathBuf};

struct Entry {
    name: String,
    path: Option<PathBuf>,
}

impl Entry {
    fn id(&self) -> blake3::Hash {
        blake3::hash(
            self.path
                .as_ref()
                .map_or(b"stock", |p| p.as_os_str().as_encoded_bytes()),
        )
    }
}

#[derive(Default)]
pub(in crate::menu) struct Themes {
    entries: Vec<Entry>,
    file: Option<PathBuf>,
}

fn direct(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn installed(path: &Path) -> Option<Entry> {
    if !direct(path)
        || !path
            .join("capabilities.xml")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    {
        return None;
    }
    let theme = Theme::open(path).ok()?;
    let title = theme.capabilities().theme_name.trim();
    let title = if title.is_empty() {
        path.file_name()?.to_str()?
    } else {
        title
    };
    let name = title.chars().filter(|c| !c.is_control()).take(80).collect();
    Some(Entry {
        name,
        path: Some(path.canonicalize().ok()?),
    })
}

impl Themes {
    pub fn discover(default: &Path, collection: &Path, storage: Option<&Storage>) -> Self {
        let children = if direct(collection) {
            fs::read_dir(collection).ok()
        } else {
            None
        };
        Self::discover_from(default, storage, children.into_iter().flatten())
    }

    pub(super) fn discover_from(
        default: &Path,
        storage: Option<&Storage>,
        children: impl Iterator<Item = std::io::Result<fs::DirEntry>>,
    ) -> Self {
        const MAX_CANDIDATES: usize = 256;
        // Directory order is unspecified. Keep only the smallest visible directory
        // names, then open manifests in that order once the scan is complete.
        let mut candidates = BinaryHeap::with_capacity(MAX_CANDIDATES);
        for (index, child) in children.enumerate() {
            if index == 4096 {
                // A partial collection would depend on filesystem order.
                candidates.clear();
                break;
            }
            let Ok(child) = child else { continue };
            if child.file_name().as_encoded_bytes().starts_with(b".")
                || !child.file_type().is_ok_and(|kind| kind.is_dir())
            {
                continue;
            }
            let path = child.path();
            if candidates.len() < MAX_CANDIDATES {
                candidates.push(path);
            } else if let Some(mut largest) = candidates.peek_mut()
                && path < *largest
            {
                *largest = path;
            }
        }
        let mut entries: Vec<_> = installed(default).into_iter().collect();
        for path in candidates.into_sorted_vec() {
            if let Some(entry) = installed(&path) {
                entries.push(entry);
                if entries.len() >= 64 {
                    break;
                }
            }
        }
        if entries.is_empty() {
            return Self::default();
        }
        entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.path.clone()));
        entries.insert(
            0,
            Entry {
                name: "Stock".into(),
                path: None,
            },
        );
        let file = storage.and_then(|storage| {
            let dir = storage.directory()?;
            let library = storage.library.canonicalize().ok()?;
            let id = blake3::hash(library.as_os_str().as_encoded_bytes());
            Some(dir.join(format!("appearance-{id}.txt")))
        });
        Self { entries, file }
    }

    pub fn available(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn current(&self, options: Option<&Options>) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.path.as_ref() == options.map(|o| &o.path))
    }

    pub fn label(&self, index: Option<usize>) -> &str {
        index.map_or("External", |i| &self.entries[i].name)
    }

    pub fn saved(&self) -> Option<Option<&Path>> {
        let id = preference(&read(self.file.as_ref()?)?, "Theme")?;
        let index = self.entries.iter().position(|e| e.id() == id)?;
        self.choice(index)
    }

    // None is an invalid/stale choice; Some(None) is the stock browser.
    pub fn choice(&self, index: usize) -> Option<Option<&Path>> {
        let path = self.entries.get(index)?.path.as_deref();
        if let Some(path) = path
            && (!direct(path) || path.canonicalize().ok()? != path)
        {
            return None;
        }
        Some(path)
    }

    pub fn remember(&self, index: usize) {
        if let Some(file) = &self.file
            && let Err(err) = save(file, [("Theme", self.entries[index].id())])
        {
            retroflux_core::log!("Could not save theme choice: {}", err.kind());
        }
    }
}
