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

fn article(word: &str) -> Option<&'static str> {
    ["A", "An", "The"]
        .into_iter()
        .find(|a| a.eq_ignore_ascii_case(word))
}

// Treat a comma as catalog notation only at the end of the main title.
// Leave normal prose and punctuation in the subtitle alone.
fn display_title(title: &str) -> String {
    let main = title.split_once(" - ").map_or(title, |(main, _)| main);
    if let Some((name, word)) = main.rsplit_once(", ")
        && !name.is_empty()
        && let Some(prefix) = article(word)
    {
        let subtitle = &title[main.len()..];
        return format!("{prefix} {name}{subtitle}");
    }
    title.to_owned()
}

/// Format a single filename stem without sibling-specific disambiguation.
pub fn game_title(stem: &str) -> String {
    display_title(split_tags(unprefixed(stem)).0)
}

impl Game {
    /// The part of the display name used for sorting and initial jumps.
    pub fn sort_title(&self) -> &str {
        match self.name.split_once(' ') {
            Some((word, rest)) if !rest.is_empty() && article(word).is_some() => rest,
            _ => &self.name,
        }
    }
}

pub fn unprefixed(name: &str) -> &str {
    if let Some((number, title)) = name.split_once(") ")
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && !title.trim().is_empty()
    {
        return title;
    }
    name
}

// Sorting metadata lives only for the duration of a listing.
pub struct Candidate {
    pub game: Game,
    pub explicit: bool,
    prefix: String,
}

impl Candidate {
    pub fn new(mut game: Game, alias: Option<&str>) -> Self {
        let name = alias.unwrap_or(&game.name);
        let title = unprefixed(name);
        let prefix = name[..name.len() - title.len()].to_owned();
        game.name = title.to_owned();
        Self {
            game,
            prefix,
            explicit: alias.is_some(),
        }
    }
}

pub fn label_games(mut games: Vec<Candidate>, sort: bool) -> Vec<Game> {
    let mut groups = BTreeMap::<String, Vec<(usize, Vec<String>)>>::new();
    for (i, candidate) in games.iter().enumerate() {
        if candidate.explicit {
            continue;
        }
        let (title, tags) = split_tags(&candidate.game.name);
        groups
            .entry(display_title(title))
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
            .any(|(i, _)| games[*i].game.emulator != games[*first].game.emulator);
        for (index, tags) in group {
            let game = &mut games[index].game;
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
    distinguish(&mut games);
    if sort {
        games.sort_by_cached_key(|g| sort_key(&format!("{}{}", g.prefix, g.game.sort_title())));
    }
    games.into_iter().map(|g| g.game).collect()
}

// Prefer explicit aliases, then physical paths. Changing recent-play order or
// directory iteration order must not move a suffix to another copy.
fn distinguish(games: &mut [Candidate]) {
    let mut priority: Vec<_> = games.iter_mut().collect();
    priority.sort_by(|a, b| {
        b.explicit
            .cmp(&a.explicit)
            .then_with(|| a.game.path.cmp(&b.game.path))
    });
    let mut used = HashMap::new();
    for candidate in priority {
        let game = &mut candidate.game;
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
