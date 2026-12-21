//! ES-DE 0b2897d: FileData.cpp/.h, FileSystemUtil::getStem and THEMES.md.
//! Trust the configured data directory, not its contents. Path checks assume
//! directories aren't concurrently replaced between inspection and use.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::{Game, System};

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

/// A deferred lookup keyed by the physical ROM path, not its display title.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Media {
    root: PathBuf,
    directory: &'static str,
    rom: PathBuf,
}

impl Game {
    /// Build a lookup without touching the filesystem. The file may not exist.
    pub fn media(&self, kind: &str) -> Option<Media> {
        let directory = match kind {
            "manual" => "manuals",
            "custom" => "custom",
            _ => VARIANTS.iter().find(|(key, _)| *key == kind)?.1,
        };
        let rom = self.path.strip_prefix(&self.system.root).ok()?;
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
        Some(Media {
            root: self.system.media.clone(),
            directory,
            rom: rom.to_owned(),
        })
    }

    /// Blocking convenience lookup for a single media type.
    pub fn media_path(&self, kind: &str) -> Option<PathBuf> {
        self.media(kind)?.resolve()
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

impl Media {
    /// Blocking lookup in ES-DE extension order, mirroring ROM subfolders.
    pub fn resolve(&self) -> Option<PathBuf> {
        if !valid_root(&self.root) {
            return None;
        }
        let mut path = self.root.join(self.directory);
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
        for extension in extensions(self.directory) {
            path.set_extension(extension);
            if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                return Some(path);
            }
        }
        None
    }
}

impl System {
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

#[cfg(test)]
mod tests;
