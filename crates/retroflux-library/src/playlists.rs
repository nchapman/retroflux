use std::collections::HashSet;

use crate::{Game, is_compressed, supported, text};

// Only match exact names from this physical directory's eligible entries.
// Never resolve a path supplied by a playlist or open a referenced image.
pub fn group(siblings: &mut Vec<Game>, mut member: impl FnMut(&Game, &str)) {
    let playlists = siblings.iter().filter(|g| supported(&g.path, &["m3u"]));
    let mut covered = HashSet::new();
    let mut discs = None;
    for playlist in playlists {
        let discs = discs.get_or_insert_with(|| {
            siblings
                .iter()
                .filter(|g| supported(&g.path, &["chd", "cue", "iso", "pbp", "gdi"]))
                // The loader doesn't decompress files a playlist refers to.
                .filter(|g| !is_compressed(&g.path))
                .filter_map(|g| g.path.file_name()?.to_str())
                .collect::<HashSet<_>>()
        });
        if discs.len() < 2 {
            return;
        }
        let Ok(text) = text(&playlist.path) else {
            continue;
        };
        if let Some(members) = members(&text, discs) {
            for name in members {
                member(playlist, name);
                covered.insert(name.to_owned());
            }
        }
    }
    if !covered.is_empty() {
        siblings.retain(|g| {
            !g.path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| covered.contains(n))
        });
    }
}

fn members<'a>(text: &'a str, discs: &HashSet<&str>) -> Option<HashSet<&'a str>> {
    if text.contains('\0') {
        return None;
    }
    let mut members = HashSet::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains(['\\', ':']) || !discs.contains(line) {
            return None;
        }
        members.insert(line);
    }
    (members.len() >= 2).then_some(members)
}
