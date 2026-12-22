//! Map library records and actions onto the Clean modal components.
use super::{Message, browser_view};
use retroflux_library::Game;
use retroflux_ui::ListState;
use retroflux_ui::clean::{Icon, PanelRow, Screen};

pub(super) fn actions(
    screen: &mut Screen<'_, Message>,
    cursor: &mut ListState,
    title: &str,
    system: &str,
    rows: &[(&str, Icon, Message)],
) {
    let rows = rows.iter().map(|&(label, icon, action)| PanelRow {
        label,
        icon: Some(icon),
        trailing: match action {
            Message::StartFresh | Message::ToggleFavorite => None,
            _ => Some(Icon::Chevron),
        },
        action,
    });
    screen.choice_panel(
        &format!("{system} · Game Actions"),
        title,
        cursor,
        rows,
        Message::Back,
        Message::Confirm,
    );
}

pub(super) fn details(screen: &mut Screen<'_, Message>, game: &Game, play: bool) {
    let metadata = &game.metadata;
    let filename = game.path.file_name().unwrap_or_default().to_string_lossy();
    let mut summary = Vec::new();
    let mut fields = Vec::new();
    let mut icon = None;
    let mut note = String::new();
    if metadata.is_suppressed() {
        summary.push("No metadata available".to_owned());
    } else {
        let rating = browser_view::rating(metadata);
        if rating > 0. {
            icon = Some(Icon::Star);
            summary.push(format!("{rating:.1} / 5"));
        }
        summary.extend(
            [metadata.genre(), metadata.developer()]
                .into_iter()
                .flatten()
                .map(str::to_owned),
        );
        let plays = game.play_count();
        let minutes = game.play_time().as_secs() / 60;
        let status = if metadata.flag("completed") {
            "Completed"
        } else if plays > 0 {
            "In progress"
        } else {
            "Unplayed"
        };
        let last = game.last_played().map_or_else(
            || "Never".to_owned(),
            |date| {
                let days = (chrono::Local::now().date_naive() - date.date()).num_days();
                match days {
                    0 => "Today".to_owned(),
                    1 => "Yesterday".to_owned(),
                    2..=30 => format!("{days} days ago"),
                    _ => date.date().to_string(),
                }
            },
        );
        fields.extend([
            ("Status", status.to_owned()),
            ("Last played", last),
            ("Times played", plays.to_string()),
            ("Play time", format!("{}h {}m", minutes / 60, minutes % 60)),
        ]);
        if let Some(description) = metadata.description() {
            note.push_str(description);
        }
    }
    if summary.is_empty() {
        summary.push(filename.into_owned());
    } else {
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(&filename);
    }
    screen.details_panel(
        (&format!("{} · Details", game.system.name), &game.name),
        (icon, &summary.join(" · ")),
        &fields,
        &note,
        Message::Back,
        play.then_some(Message::PlayDetails),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use retroflux_library::System;
    use retroflux_ui::Viewport;
    use retroflux_ui::clean::{Style, ui};

    #[test]
    fn details_steal_action_focus_without_offering_play_in_browse_mode() {
        let system = System::new("gb".into(), "data".into());
        let game = Game::new("Moon Garden.gb".into(), system.into());
        let mut ui = ui();
        let viewport = Viewport::new(320, 240, 480., 1.).unwrap();
        let rows = [
            ("Details", Icon::Info, Message::Details),
            ("Favorite", Icon::Heart, Message::ToggleFavorite),
        ];
        for play in [false, true] {
            let mut screen = Screen::new(&mut ui, viewport, Style::Library);
            actions(
                &mut screen,
                &mut ListState::new(1),
                &game.name,
                &game.system.name,
                &rows,
            );
            details(&mut screen, &game, play);
            let frame = screen.finish();
            assert_eq!(
                frame.confirm().copied(),
                play.then_some(Message::PlayDetails)
            );
            assert_eq!(frame.hit_test(1., 1.), Some(&Message::Back));
        }
    }
}
