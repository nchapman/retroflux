use std::collections::{BTreeMap, HashMap};

use crate::Game;

pub fn system(name: &str) -> (&str, Option<&str>) {
    if let Some((title, id)) = name.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
        && !title.trim().is_empty()
        && !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return (title.trim_end(), Some(id));
    }
    (name, None)
}

// Compare numeric runs by significant length, then lexically. This works for
// arbitrarily long serial numbers without parsing into a fixed-width integer.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Number(usize, String),
    Text(String),
}

pub fn sort_key(name: &str) -> Vec<Part> {
    let mut key = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digit = rest.as_bytes()[0].is_ascii_digit();
        let end = rest
            .find(|c: char| c.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (part, tail) = rest.split_at(end);
        key.push(if digit {
            let significant = part.trim_start_matches('0');
            Part::Number(significant.len(), significant.to_owned())
        } else {
            Part::Text(part.to_lowercase())
        });
        rest = tail;
    }
    key
}

// Only peel complete, whitespace-separated trailing groups. Parentheses
// inside a title, an unmatched bracket or a title made of brackets stay put.
fn split_tags(stem: &str) -> (&str, Vec<&str>) {
    let mut title = stem.trim_end();
    let mut tags = Vec::new();
    loop {
        let (open, close) = match title.as_bytes().last() {
            Some(b')') => ('(', ')'),
            Some(b']') => ('[', ']'),
            _ => break,
        };
        let Some(pos) = title.rfind(open) else { break };
        let prefix = title[..pos].trim_end();
        let inner = &title[pos + 1..title.len() - 1];
        if prefix.is_empty() || prefix.len() == pos || inner.is_empty() || inner.contains(close) {
            break;
        }
        tags.push(&title[pos..]);
        title = prefix;
    }
    tags.reverse();
    (title, tags)
}

pub fn label_games(games: &mut [Game]) {
    // Directory iteration order must never decide which copy gets a suffix.
    games.sort_by(|a, b| a.path.cmp(&b.path));
    label_in_place(games);
    games.sort_by_cached_key(|game| sort_key(&game.name));
}

// Collections can repeat a path and need to retain the author's order.
pub fn label_in_place(games: &mut [Game]) {
    let mut groups = BTreeMap::<String, Vec<(usize, Vec<String>)>>::new();
    for (i, game) in games.iter().enumerate() {
        let (title, tags) = split_tags(&game.name);
        groups
            .entry(title.to_owned())
            .or_default()
            .push((i, tags.into_iter().map(str::to_owned).collect()));
    }
    for (title, group) in groups {
        let (first, tags) = &group[0];
        let shared = (0..tags.len())
            .take_while(|&j| group.iter().all(|(_, t)| t.get(j) == Some(&tags[j])))
            .count();
        let mixed = group
            .iter()
            .any(|(i, _)| games[*i].emulator != games[*first].emulator);
        for (index, tags) in group {
            let game = &mut games[index];
            game.name.clone_from(&title);
            for tag in &tags[shared..] {
                game.name.push(' ');
                game.name.push_str(tag);
            }
            if mixed && let Some(id) = &game.emulator {
                game.name.push_str(&format!(" ({id})"));
            }
        }
    }
    // A different file extension or a lossy filename can still collide.
    // Retain every path, even if no more descriptive distinction is known.
    let mut used = HashMap::new();
    for game in games {
        let mut collides =
            |name: &str| *used.entry(name.to_owned()).or_insert(&game.path) != &game.path;
        if collides(&game.name) {
            let base = format!(
                "{} [{}]",
                game.name,
                game.path.extension().unwrap_or_default().to_string_lossy()
            );
            game.name.clone_from(&base);
            let mut n = 2;
            while collides(&game.name) {
                game.name = format!("{base} #{n}");
                n += 1;
            }
        }
    }
}
