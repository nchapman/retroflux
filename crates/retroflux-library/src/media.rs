//! ES-DE 0b2897d: FileData.cpp/.h, FileSystemUtil::getStem and THEMES.md.
//! Trust the configured data directory, not its contents. Path checks assume
//! directories aren't concurrently replaced between inspection and use.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use crate::{Folder, Game, System};

// Only these types participate in theme variant overrides.
const VARIANTS: &[(&str, &str)] = &[
    ("miximage", "miximages"),
    ("marquee", "marquees"),
    ("screenshot", "screenshots"),
    ("titlescreen", "titlescreens"),
    ("cover", "covers"),
    ("backcover", "backcovers"),
    ("3dbox", "3dboxes"),
    ("physicalmedia", "physicalmedia"),
    ("fanart", "fanart"),
    ("video", "videos"),
];

fn extensions(directory: &str) -> &'static [&'static str] {
    match directory {
        "videos" => &["mp4", "mkv", "avi", "wmv", "mov", "webm", "m4v"],
        "manuals" => &["pdf"],
        _ => &["png", "jpg", "webp"],
    }
}

/// An owned media lookup suitable for a background worker.
pub type Media = MediaKey<'static>;

/// A deferred lookup keyed by the physical ROM path, not its display title.
/// Layout can compare these keys without copying paths on cache hits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaKey<'a> {
    root: Cow<'a, Path>,
    directories: &'static [&'static str],
    folder: bool,
    rom: Cow<'a, Path>,
}

impl Game {
    /// Build a lookup without touching the filesystem. The file may not exist.
    pub fn media(&self, kind: &str) -> Option<Media> {
        self.media_key(kind).map(MediaKey::into_owned)
    }

    /// Build a key borrowing this game for a synchronous cache lookup.
    pub fn media_key(&self, kind: &str) -> Option<MediaKey<'_>> {
        MediaKey::new(&self.system, &self.path, kind, false)
    }

    /// Blocking convenience lookup for a single media type.
    pub fn media_path(&self, kind: &str) -> Option<PathBuf> {
        self.media(kind)?.resolve()
    }
}

impl Folder {
    /// Defer lookup using the full directory name, even if it contains dots.
    pub fn media(&self, kind: &str) -> Option<Media> {
        self.media_key(kind).map(MediaKey::into_owned)
    }

    /// Build a key borrowing this folder for a synchronous cache lookup.
    pub fn media_key(&self, kind: &str) -> Option<MediaKey<'_>> {
        MediaKey::new(&self.system, &self.path, kind, true)
    }
}

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn valid_root(root: &Path) -> bool {
    let Some(parent) = root.parent() else {
        return false;
    };
    parent.ends_with("downloaded_media")
        && root.file_name().is_some()
        && directory(parent)
        && directory(root)
}

impl<'a> MediaKey<'a> {
    fn new(system: &'a System, path: &'a Path, kind: &str, folder: bool) -> Option<Self> {
        let directories: &'static [&str] = match kind {
            // FileData::getImagePath is a lookup order, not a variant probe.
            "image" => &["miximages", "screenshots", "titlescreens", "covers"],
            "manual" => &["manuals"],
            "custom" => &["custom"],
            _ => std::slice::from_ref(&VARIANTS.iter().find(|(key, _)| *key == kind)?.1),
        };
        let rom = path.strip_prefix(&system.root).ok()?;
        rom.file_name()?;
        for component in rom.components() {
            let Component::Normal(name) = component else {
                return None;
            };
            // Each component is pushed separately; never reinterpret a drive prefix.
            if name.as_encoded_bytes().contains(&b':') || name.as_encoded_bytes().contains(&b'\\') {
                return None;
            }
        }
        Some(Self {
            root: Cow::Borrowed(&system.media),
            directories,
            folder,
            // A compressed game shares artwork with the original file.
            rom: match crate::compression::original_name(rom) {
                Some(name) if !folder => Cow::Owned(rom.with_file_name(name)),
                _ => Cow::Borrowed(rom),
            },
        })
    }

    /// Detach a validated lookup from the listing for storage or dispatch.
    pub fn into_owned(self) -> Media {
        Media {
            root: Cow::Owned(self.root.into_owned()),
            rom: Cow::Owned(self.rom.into_owned()),
            directories: self.directories,
            folder: self.folder,
        }
    }

    /// Blocking lookup in ES-DE extension order, mirroring ROM subfolders.
    pub fn resolve(&self) -> Option<PathBuf> {
        self.find_map(|path| Some(path.to_owned()))
    }

    /// Try regular files in ES-DE order until a candidate can be used.
    pub fn find_map<T>(&self, mut load: impl FnMut(&Path) -> Option<T>) -> Option<T> {
        if !valid_root(&self.root) {
            return None;
        }
        self.directories
            .iter()
            .find_map(|dir| self.resolve_in(dir, &mut load))
    }

    fn resolve_in<T>(&self, dir: &str, load: &mut impl FnMut(&Path) -> Option<T>) -> Option<T> {
        let mut path = self.root.join(dir);
        if !directory(&path) {
            return None;
        }
        for part in self.rom.parent()? {
            path.push(part);
            if !directory(&path) {
                return None;
            }
        }
        path.push(self.rom.file_name()?);
        if self.folder {
            // Give set_extension an empty suffix to replace, preserving every dot.
            path.as_mut_os_string().push(".");
        }
        for extension in extensions(dir) {
            path.set_extension(extension);
            if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                && let Some(value) = load(&path)
            {
                return Some(value);
            }
        }
        None
    }
}

impl System {
    /// Cheap negative check before walking a system for an artwork trigger.
    pub fn has_media_directory(&self, kind: &str) -> bool {
        VARIANTS.iter().any(|(key, dir)| {
            *key == kind && valid_root(&self.media) && directory(&self.media.join(dir))
        })
    }

    /// Blocking hint for theme overrides. Inspect at most 512 entries per
    /// type, so a large or unrelated tree can cause a false negative.
    pub fn available_media(&self) -> Vec<String> {
        if !valid_root(&self.media) {
            return Vec::new();
        }
        VARIANTS
            .iter()
            .filter(|(_, dir)| has_media(self.media.join(dir), extensions(dir)))
            .map(|(key, _)| (*key).to_owned())
            .collect()
    }
}

fn has_media(root: PathBuf, extensions: &[&str]) -> bool {
    if !directory(&root) {
        return false;
    }
    let mut pending = vec![root];
    let mut remaining = 512;
    while let Some(path) = pending.pop() {
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        for entry in entries.take(remaining) {
            remaining -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file()
                && entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| extensions.contains(&e))
            {
                return true;
            }
        }
        if remaining == 0 {
            break;
        }
    }
    false
}

/// One inspection pass over a single system. Share directory probes between
/// siblings, never candidate results or observations from before staging.
pub(super) fn artwork_probe<'a>(
    data: &'a Path,
    id: &'a str,
) -> impl FnMut(&Path) -> io::Result<bool> + 'a {
    use crate::edits::checked_directory;
    let mut folder = None;
    let mut root = None;
    let mut directories = Vec::new();
    move |relative| {
        let parent = relative.parent().unwrap();
        if folder.as_deref() != Some(parent) {
            root = checked_directory(data, &Path::new("downloaded_media").join(id))?;
            folder = Some(parent.to_owned());
            directories.clear();
        }
        let Some(root) = &root else { return Ok(false) };
        // Include custom artwork, videos and dangling links, but not manuals.
        // Probe lazily: an existing miximage usually ends the search.
        let kinds = VARIANTS.iter().map(|(_, dir)| *dir).chain(["custom"]);
        for (index, kind) in kinds.enumerate() {
            if index == directories.len() {
                directories.push(checked_directory(root, &Path::new(kind).join(parent))?);
            }
            let Some(dir) = &directories[index] else {
                continue;
            };
            let stem = dir.join(crate::content_stem(relative).unwrap());
            for extension in extensions(kind) {
                match stem.with_added_extension(extension).symlink_metadata() {
                    Ok(_) => return Ok(true),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
