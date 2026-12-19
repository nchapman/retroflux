//! Shared styling and rendering for the library and in-game menus.
mod graphics;
pub(crate) use graphics::Graphics;
use retroflux_ui::{Color, Element, ListState, Ui, column, list, row, spacer, text};

pub(crate) fn new() -> Ui {
    const FONT: &[u8] = include_bytes!("../../../crates/retroflux-ui/fonts/InterTight.ttf");
    Ui::with_font("Inter Tight", FONT.to_vec())
}

pub(crate) const INK: Color = Color::rgb(30, 33, 31);
pub(crate) const PAPER: Color = Color::rgb(247, 249, 246);
pub(crate) const MUTED: Color = Color::rgb(156, 161, 157);

/// Keep scroll cues in the same place for every library and settings list.
pub(crate) fn menu_list<'a, M>(
    state: &'a mut ListState,
    count: usize,
    height: f32,
    build: impl FnMut(usize, bool) -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    let marker = |up: bool| {
        let bars = (0..6).map(|i| {
            let width = 5.0 + 7.0 * if up { i } else { 5 - i } as f32;
            let bar = row([])
                .width(width)
                .height(1.0)
                .background(Color::rgb(68, 73, 69));
            row([spacer(), bar, spacer()])
        });
        column(bars).padding_y(1.0)
    };
    list(state, count, height, build).scroll_indicators(8.0, marker(true), marker(false))
}

pub(crate) fn title<M>(name: &str) -> Element<'_, M> {
    row([text(name, 22.0)])
        .height(48.0)
        .padding_x(16.0)
        .color(MUTED)
}

pub(crate) fn item<'a, M>(
    name: impl Into<std::borrow::Cow<'a, str>>,
    selected: bool,
    status: impl Into<std::borrow::Cow<'a, str>>,
) -> Element<'a, M> {
    let mut pill = row([text(name, 28.0)]).padding_x(16.0).padding_y(3.0);
    if selected {
        pill = pill.background(PAPER).color(Color::BLACK).pill();
    }
    row([pill, spacer(), text(status, 18.0).color(MUTED)]).gap(6.0)
}

pub(crate) const HINT_HEIGHT: f32 = 52.0;

pub(crate) fn hint<'a, M>(key: &'static str, label: &str, compact: bool) -> Element<'a, M> {
    // Center the badge with equal top, bottom and leading insets.
    let (height, size) = if compact {
        (36.0, 15.0)
    } else {
        (HINT_HEIGHT, 21.0)
    };
    let gap = (height / 6.0).round();
    let diameter = height - 2.0 * gap;
    let badge = text(key, size + 3.0)
        .width(diameter)
        .height(diameter)
        .center_text()
        .color(MUTED)
        .background(PAPER)
        .pill();
    row([badge, text(label.to_uppercase(), size).padding_x(gap)])
        .padding_x(gap)
        .height(height)
}

pub(crate) fn hint_group<'a, M>(
    buttons: impl IntoIterator<Item = Element<'a, M>>,
) -> Element<'a, M> {
    row(buttons).background(INK).pill()
}
