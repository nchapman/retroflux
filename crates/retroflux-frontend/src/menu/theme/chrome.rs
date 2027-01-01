//! Overlay geometry follows ES-DE 0b2897d's HelpComponent, DateTimeComponent
//! and SystemStatusComponent. Prompts describe Retroflux's own input bindings.
use std::fmt::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use retroflux_theme::Element;
use retroflux_ui::{Color, Rect, TextAlign, TextStyle};

use super::{Message, Painter, assets::Bitmap};
use crate::power::Battery;

#[derive(Clone, Copy)]
pub(super) struct Status {
    pub menu: bool,
    pub system: bool,
    pub battery: Option<Battery>,
    pub can_back: bool,
    pub play: bool,
    pub actions: bool,
}

fn visible(scope: Option<&str>, menu: bool) -> bool {
    match scope {
        Some("none") => false,
        Some("view") => !menu,
        Some("menu") => menu,
        _ => true,
    }
}

fn includes(entries: Option<&str>, key: &str) -> bool {
    entries.is_none_or(|list| {
        list.split(|c: char| c == ',' || c.is_whitespace())
            .any(|s| s.eq_ignore_ascii_case("all") || s.eq_ignore_ascii_case(key))
    })
}

pub(super) fn draw(p: &mut Painter<'_>, e: &Element, status: Status) -> Option<Instant> {
    if !visible(e.string("scope"), status.menu) {
        return None;
    }
    let mut chrome = Chrome {
        e,
        dimmed: status.menu && e.kind == "helpsystem",
        opacity: 1.,
    };
    chrome.opacity = chrome.number("opacity", 1.).clamp(0., 1.);
    if chrome.opacity == 0. {
        return None;
    }
    match e.kind.as_str() {
        "clock" => {
            chrome.clock(p);
            let seconds = e
                .string("format")
                .is_some_and(|s| s.contains("%S") || s.contains("%T") || s.contains("%r"));
            let period = if seconds { 1000 } else { 60_000 };
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            return Some(Instant::now() + Duration::from_millis(period - now % period));
        }
        "helpsystem" => chrome.help(p, status),
        "systemstatus" if includes(e.string("entries"), "battery") => {
            if let Some(battery) = status.battery {
                chrome.battery(p, battery);
            }
        }
        _ => {}
    }
    None
}

struct Chrome<'a> {
    e: &'a Element,
    dimmed: bool,
    opacity: f32,
}

impl Chrome<'_> {
    fn property<T>(&self, key: &str, read: fn(&Element, &str) -> Option<T>) -> Option<T> {
        if self.dimmed
            && let Some(value) = read(self.e, &format!("{key}Dimmed"))
        {
            return Some(value);
        }
        read(self.e, key)
    }

    fn number(&self, key: &str, default: f32) -> f32 {
        self.property(key, Element::float).unwrap_or(default)
    }

    fn color(&self, key: &str, default: u32) -> Color {
        let packed = self.property(key, Element::color).unwrap_or(default);
        super::color(super::alpha(packed, self.opacity))
    }

    // Padding expands the background without moving the content's anchor.
    fn place(&self, p: &mut Painter<'_>, width: f32, height: f32) -> Rect {
        let e = self.e;
        let (pos, origin) = match e.kind.as_str() {
            "clock" => ([0.018, 0.016], [0., 0.]),
            "systemstatus" => ([0.982, 0.016], [1., 0.]),
            _ => (
                [0.012, if p.height > p.width { 0.975 } else { 0.9515 }],
                [0., 0.],
            ),
        };
        let [x, y] = self.property("pos", Element::pair).unwrap_or(pos);
        let [ox, oy] = self.property("origin", Element::pair).unwrap_or(origin);
        let bounds = Rect {
            x: x * p.width - width * ox.clamp(0., 1.),
            y: y * p.height - height * oy.clamp(0., 1.),
            width,
            height,
        };
        let background = self.color("backgroundColor", 0);
        if background.0[3] != 0 {
            let padding = |key, scale| {
                e.pair(key)
                    .unwrap_or_default()
                    .map(|v| v.clamp(0., 1.) * scale)
            };
            let [left, right] = padding("backgroundHorizontalPadding", p.width);
            let [top, bottom] = padding("backgroundVerticalPadding", p.height);
            let radius = e
                .float("backgroundCornerRadius")
                .unwrap_or_default()
                .clamp(0., 0.5)
                * p.width;
            p.canvas.fill(
                Rect {
                    x: bounds.x - left,
                    y: bounds.y - top,
                    width: width + left + right,
                    height: height + top + bottom,
                },
                background,
                radius,
            );
        }
        bounds
    }

    fn clock(&self, p: &mut Painter<'_>) {
        let e = self.e;
        let now = chrono::Local::now();
        let format = e.string("format").unwrap_or("%H:%M");
        let mut time = String::new();
        // Chrono's Display may fail for an invalid directive in a user theme.
        if write!(time, "{}", now.format(format)).is_err() {
            time = now.format("%H:%M").to_string();
        }
        let [w, h] = e.pair("size").unwrap_or_default();
        let mut size = self.number("fontSize", 0.035).clamp(0.001, 1.5) * p.width.min(p.height);
        if h > 0. {
            size = size.min(2. * h * p.height);
        }
        let style = TextStyle {
            size,
            color: self.color("color", u32::MAX),
            font: e.path("fontPath"),
            align: match e.string("horizontalAlignment") {
                Some("center") => TextAlign::Center,
                Some("right") => TextAlign::Right,
                _ => TextAlign::Left,
            },
            line_spacing: 1.,
            ..Default::default()
        };
        let width = if w > 0. {
            w * p.width
        } else {
            p.canvas.text_width(&time, style)
        };
        let height = if h > 0. { h * p.height } else { size };
        let mut bounds = self.place(p, width, height);
        let align = match e.string("verticalAlignment") {
            Some("top") => 0.,
            Some("bottom") => 1.,
            _ => 0.5,
        };
        bounds.y += (height - size) * align;
        bounds.height = size;
        p.canvas.text(bounds, &time, style);
    }

    fn battery(&self, p: &mut Painter<'_>, battery: Battery) {
        let height = self.number("height", 0.035).clamp(0.01, 0.5) * p.width.min(p.height);
        let style = TextStyle {
            size: height * self.number("textRelativeScale", 0.9).clamp(0.5, 1.),
            color: self.color("color", u32::MAX),
            font: self.e.path("fontPath"),
            align: TextAlign::Right,
            ..Default::default()
        };
        let icon = self
            .e
            .path(battery_key(battery))
            .and_then(|path| bitmap(p, path, height, style.color));
        // Reserve the widest reading so that the icon stays still as the level changes.
        let text_width = p.canvas.text_width("100%", style);
        let width = icon
            .as_ref()
            .map_or(height * 1.6, |image| height * image.aspect);
        let bounds = self.place(p, width + text_width, height);
        if let Some(image) = icon {
            p.canvas.image(
                Rect { width, ..bounds },
                image.width,
                image.height,
                image.pixels,
            );
        } else {
            battery_fallback(p, bounds, style, battery);
        }
        p.canvas.text(
            Rect {
                x: bounds.x + width,
                width: text_width,
                ..bounds
            },
            &format!("{}%", battery.percent),
            style,
        );
    }

    fn help(&self, p: &mut Painter<'_>, status: Status) {
        let e = self.e;
        let default_size = if p.height > p.width { 0.025 } else { 0.035 };
        let size = self.number("fontSize", default_size).clamp(0.001, 1.5) * p.width.min(p.height);
        let relative = self.number("entryRelativeScale", 1.).clamp(0.2, 3.);
        // ES-DE uses 1.25 times the cap height. Canvas exposes the em, not
        // the cap height; estimate the latter at 0.75 em.
        let height = size * 0.75 * 1.25;
        let icon_height = height / relative.max(1.);
        let gap = self.number("iconTextSpacing", 0.00416).clamp(0., 0.04) * p.width;
        let spacing = self.number("entrySpacing", 0.00833).clamp(0., 0.04) * p.width;
        let icon_color = self.color("iconColor", 0x777777ff);
        let style = TextStyle {
            size: size * relative.min(1.),
            color: self.color("textColor", 0x777777ff),
            font: e.path("fontPath"),
            ..Default::default()
        };
        let mut items = Vec::new();
        let mut width = 0.;
        for (key, label, action) in prompts(status) {
            if !includes(e.string("entries"), key) {
                continue;
            }
            let label = match e.string("letterCase") {
                Some("lowercase") => label.to_lowercase(),
                Some("capitalize") => label.to_owned(),
                _ => label.to_uppercase(),
            };
            let image =
                button_path(e, key).and_then(|path| bitmap(p, path, icon_height, icon_color));
            let caption = match key {
                "up/down" => "↕".to_owned(),
                "left/right" => "↔".to_owned(),
                _ => key.to_uppercase(),
            };
            let fallback_aspect = if key == "start" { 2.6 } else { 1. };
            let icon_width = icon_height * image.as_ref().map_or(fallback_aspect, |i| i.aspect);
            let label_width = p.canvas.text_width(&label, style);
            if !items.is_empty() {
                width += spacing;
            }
            width += icon_width + gap + label_width;
            items.push((image, caption, icon_width, label, label_width, action));
        }
        if items.is_empty() {
            return;
        }
        let mut row = self.place(p, width, height);
        let text_first = e.string("entryLayout") == Some("textFirst");
        for (image, caption, icon_width, label, label_width, action) in items {
            let icon = Rect {
                x: row.x + if text_first { label_width + gap } else { 0. },
                y: row.y + (height - icon_height) / 2.,
                width: icon_width,
                height: icon_height,
            };
            if let Some(image) = image {
                p.canvas
                    .image(icon, image.width, image.height, image.pixels);
            } else {
                p.canvas.fill(icon, icon_color, icon_height / 2.);
                p.canvas.text(
                    icon,
                    &caption,
                    TextStyle {
                        size: icon_height * 0.65,
                        color: contrast(icon_color),
                        align: TextAlign::Center,
                        weight: 700,
                        ..Default::default()
                    },
                );
            }
            p.canvas.text(
                Rect {
                    x: row.x + if text_first { 0. } else { icon_width + gap },
                    width: label_width,
                    ..row
                },
                &label,
                style,
            );
            let width = icon_width + gap + label_width;
            if let Some(action) = action {
                p.canvas.target(Rect { width, ..row }, action, false);
            }
            row.x += width + spacing;
        }
    }
}

fn battery_fallback(p: &mut Painter<'_>, bounds: Rect, style: TextStyle<'_>, battery: Battery) {
    let height = bounds.height;
    let body = Rect {
        y: bounds.y + height * 0.15,
        width: height * 1.3,
        height: height * 0.7,
        ..bounds
    };
    p.canvas.fill(body, style.color, height * 0.1);
    p.canvas.fill(
        Rect {
            x: body.x + body.width,
            y: body.y + height * 0.2,
            width: height * 0.12,
            height: height * 0.3,
        },
        style.color,
        0.,
    );
    let inset = height * 0.1;
    let empty = Rect {
        x: body.x + inset,
        y: body.y + inset,
        width: body.width - 2. * inset,
        height: body.height - 2. * inset,
    };
    p.canvas.fill(empty, contrast(style.color), 0.);
    if battery.charging {
        p.canvas.text(
            body,
            "+",
            TextStyle {
                align: TextAlign::Center,
                ..style
            },
        );
    } else {
        p.canvas.fill(
            Rect {
                width: empty.width * f32::from(battery.percent) / 100.,
                ..empty
            },
            style.color,
            0.,
        );
    }
}

fn contrast(Color([r, g, b, a]): Color) -> Color {
    let value = if u16::from(r) + u16::from(g) + u16::from(b) < 3 * 120 {
        255
    } else {
        0
    };
    Color([value, value, value, a])
}

fn bitmap(p: &mut Painter<'_>, path: &Path, height: f32, color: Color) -> Option<Bitmap> {
    let pixels = p.pixels([0., height])[1].clamp(1, 512);
    p.assets
        .get(path, [0, pixels], u32::from_be_bytes(color.0), false)
}

fn battery_key(battery: Battery) -> &'static str {
    match battery.percent {
        _ if battery.charging => "icon_icon_battery_charging",
        0..=25 => "icon_icon_battery_low",
        26..=60 => "icon_icon_battery_medium",
        61..=90 => "icon_icon_battery_high",
        _ => "icon_icon_battery_full",
    }
}

fn button_path<'a>(e: &'a Element, key: &str) -> Option<&'a Path> {
    match key {
        "up/down" => e.path("button_dpad_updown"),
        "left/right" => e.path("button_dpad_leftright"),
        _ => [
            "XBOX", "SNES", "switch", "PS", "PS4", "PS5", "PS123", "XBOX360",
        ]
        .into_iter()
        .find_map(|pad| e.path(&format!("button_button_{key}_{pad}"))),
    }
}

// ES-DE orders the prompts independently of the entries filter. Directional
// hints have no single press action; the other targets don't take row focus.
fn prompts(status: Status) -> impl Iterator<Item = (&'static str, &'static str, Option<Message>)> {
    let play = !status.menu && status.play;
    let label = if status.menu {
        "Apply"
    } else if play {
        "Play"
    } else {
        "Open"
    };
    let direction = if status.system && !status.menu {
        "left/right"
    } else {
        "up/down"
    };
    [
        (!status.menu).then_some(("start", "Settings", Some(Message::Settings))),
        Some(("a", label, Some(Message::Confirm))),
        status
            .can_back
            .then_some(("b", "Back", Some(Message::Back))),
        play.then_some(("x", "Start Fresh", Some(Message::Fresh))),
        (status.actions && !status.menu).then_some(("y", "Actions", Some(Message::Actions))),
        Some((direction, "Select", None)),
    ]
    .into_iter()
    .flatten()
}

#[cfg(test)]
mod tests;
