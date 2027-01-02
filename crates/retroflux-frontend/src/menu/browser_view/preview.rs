//! Project the selected library record onto the Clean game panel. No filesystem I/O.
use super::{Entry, Message, Screen, entry_name, rating};
use retroflux_browser::{Game, Image};
use retroflux_library::Metadata;
use retroflux_ui::clean::GamePreview;

// Limit shaping work before wrapping or composing fields. Even three visible
// lines can otherwise require laying out a megabyte of gamelist text.
pub(super) fn bounded(value: &str) -> &str {
    &value[..value.floor_char_boundary(1024)]
}

pub(super) fn draw(
    screen: &mut Screen<'_, Message>,
    entry: &Entry,
    image: Option<Image>,
    image_pending: bool,
) {
    let mut preview = GamePreview {
        title: bounded(entry_name(entry)),
        folder: matches!(entry, Entry::Folder(_)),
        image,
        image_pending,
        ..Default::default()
    };
    let (facts, history);
    if let Entry::Game(game) = entry
        && !game.metadata.is_suppressed()
    {
        let score = rating(&game.metadata);
        preview.rating = (score > 0.).then_some(score);
        facts = game_facts(&game.metadata);
        preview.facts = &facts;
        preview.description = bounded(game.metadata.description().unwrap_or_default());
        history = play_history(game);
        preview.history = &history;
    }
    screen.game_preview(preview);
}

pub(super) fn game_facts(metadata: &Metadata) -> String {
    let mut facts = Vec::new();
    if let Some(date) = metadata
        .get("releasedate")
        .filter(|s| s.len() == 15 && *s != "19700101T000000")
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S").ok())
    {
        facts.push(date.format("%Y").to_string());
    }
    if let Some(genre) = metadata.genre() {
        facts.push(bounded(genre).to_owned());
    }
    if let Some(players) = metadata.players() {
        facts.push(match bounded(players) {
            "1" => "1 player".to_owned(),
            count
                if count
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '-' | '–' | '+')) =>
            {
                format!("{} players", count.replace('-', "–"))
            }
            other => other.to_owned(),
        });
    }
    facts.join(" · ")
}

pub(in crate::menu) fn last_played(game: &Game) -> Option<String> {
    let date = game.last_played()?.date();
    let days = (chrono::Local::now().date_naive() - date).num_days();
    Some(match days {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..=30 => format!("{days} days ago"),
        _ => date.to_string(),
    })
}

pub(in crate::menu) fn play_time(game: &Game) -> String {
    let minutes = game.play_time().as_secs() / 60;
    format!("{}h {}m", minutes / 60, minutes % 60)
}

fn play_history(game: &Game) -> String {
    let mut history = if !game.play_time().is_zero() {
        format!("{} played", play_time(game))
    } else {
        match game.play_count() {
            0 if game.last_played().is_none() => return "Not yet played".to_owned(),
            0 => "Last played".to_owned(),
            1 => "Played once".to_owned(),
            n => format!("Played {n} times"),
        }
    };
    if let Some(last) = last_played(game) {
        history.push_str(" · ");
        history.push_str(&last);
    }
    history
}
