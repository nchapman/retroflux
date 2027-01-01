use super::{Color, INK, Icon, Rect, Screen, Style, TITLE_INSET, TextAlign, WHITE, label, rect};

#[cfg(test)]
mod tests;

const SECONDARY: Color = Color::rgb(212, 218, 229);
const RULE: Color = Color([255, 255, 255, 48]);

pub struct Header<'a> {
    pub title: &'a str,
    /// System name and icon beneath the game title on the pause screen only.
    pub context: &'a str,
    pub icon: Icon,
    /// Host-supplied status, e.g. local time. Empty space is not reserved.
    pub status: &'a str,
    pub battery: Option<u8>,
    pub charging: bool,
}

impl Default for Header<'_> {
    fn default() -> Self {
        Self {
            title: "",
            context: "Retroflux",
            icon: Icon::Layers,
            status: "",
            battery: None,
            charging: false,
        }
    }
}

pub struct Hint<'a, M> {
    key: &'a str,
    icon: Option<Icon>,
    label: &'a str,
    action: M,
}

impl<'a, M> Hint<'a, M> {
    pub fn new(key: &'a str, label: &'a str, action: M) -> Self {
        Self {
            key,
            icon: None,
            label,
            action,
        }
    }

    pub(super) fn icon(icon: Icon, label: &'a str, action: M) -> Self {
        Self {
            key: "",
            icon: Some(icon),
            label,
            action,
        }
    }
}

impl<M> Screen<'_, M> {
    fn reserve_top(&mut self, height: f32) {
        self.content.y += height;
        self.content.height = (self.content.height - height).max(0.);
    }

    // Snap the sprites to device pixels so fractional UI scales keep crisp edges.
    fn credit_hearts(&mut self, bounds: Rect, name_width: f32) -> Rect {
        const HEART: [&[u8; 9]; 8] = [
            b".###.###.",
            b"#+**#***#",
            b"#+******#",
            b"#******s#",
            b".#****s#.",
            b"..#**s#..",
            b"...#s#...",
            b"....#....",
        ];
        let unit = (self.em * 0.137 / self.pixel).round().max(1.) * self.pixel;
        let snap = |v: f32| (v / self.pixel).round() * self.pixel;
        let gap = self.em * 0.5;
        let inset = unit * 9. + gap;
        if bounds.width < inset * 2. + self.em {
            return bounds;
        }
        let width = (name_width + self.pixel).min(bounds.width - inset * 2.);
        let y = snap(bounds.y + bounds.height * 0.5 - unit * 4.);
        for x in [snap(bounds.x), snap(bounds.x + inset + width + gap)] {
            for (row, pixels) in HEART.iter().enumerate() {
                for (column, &color) in pixels.iter().enumerate() {
                    let tint = match color {
                        b'#' => Color::rgb(101, 32, 70),
                        b'+' => Color::rgb(255, 225, 223),
                        b'*' => Color::rgb(255, 99, 130),
                        b's' => Color::rgb(215, 53, 100),
                        _ => continue,
                    };
                    let left = x + column as f32 * unit;
                    self.canvas
                        .fill(rect(left, y + row as f32 * unit, unit, unit), tint, 0.);
                }
            }
        }
        rect(bounds.x + inset, bounds.y, width, bounds.height)
    }

    pub fn credit_header(&mut self, header: Header<'_>) {
        self.draw_header(header, true);
    }

    pub fn header(&mut self, header: Header<'_>) {
        self.draw_header(header, false);
    }

    fn draw_header(&mut self, header: Header<'_>, credit: bool) {
        let area = self.content;
        let em = self.em;
        let pause = self.style == Style::Pause;
        let mut title = label(em * 1.66, 650, WHITE);
        title.tracking = -0.05;
        title.line_spacing = 1.12;
        let height = title.size * title.line_spacing;
        let size = em * 0.85;
        let status_height = size * 1.65;
        let y = area.y
            + if pause {
                size * 0.25
            } else {
                (height - status_height) * 0.5
            };
        let mut end = area.x + area.width;
        if let Some(level) = header.battery {
            end -= status_height;
            self.battery(
                rect(end, y, status_height, status_height),
                level,
                header.charging,
            );
            if header.charging {
                end -= size * 0.85;
            }
        }
        if !header.status.is_empty() {
            if header.battery.is_some() {
                end -= size * 0.55;
            }
            let mut font = label(size, 600, WHITE);
            font.align = TextAlign::Right;
            let width =
                (self.canvas.text_width(header.status, font) + self.pixel).min(area.width * 0.3);
            end -= width;
            self.canvas
                .text(rect(end, y, width, status_height), header.status, font);
        }
        if header.battery.is_some() || !header.status.is_empty() {
            end -= em;
        }
        let mut bounds = rect(area.x, area.y, end - area.x, height);
        if credit {
            let width = self.canvas.text_width(header.title, title);
            bounds = self.credit_hearts(bounds, width);
        }
        self.canvas.text(bounds, header.title, title);
        self.reserve_top(height);
        if pause {
            let size = em * 0.88;
            let line = size * 1.44;
            let gap = em * 0.3;
            let y = self.content.y + gap;
            header
                .icon
                .draw(&mut self.canvas, rect(area.x, y, line, line), SECONDARY);
            let x = area.x + line + size * 0.48;
            self.canvas.text(
                rect(x, y, end - x, line),
                header.context,
                label(size, 500, SECONDARY),
            );
            self.reserve_top(gap + line);
        } else {
            // A list directly beneath the title mirrors the top inset. Tabs
            // replace this gap with their own, smaller margins.
            self.title_gap = self.viewport.height * TITLE_INSET;
            self.reserve_top(self.title_gap);
        }
    }

    fn battery(&mut self, bounds: Rect, percent: u8, charging: bool) {
        let size = bounds.width;
        if charging {
            Icon::Plus.draw(
                &mut self.canvas,
                rect(
                    bounds.x - size * 0.51,
                    bounds.y + size * 0.25,
                    size * 0.5,
                    size * 0.5,
                ),
                WHITE,
            );
        }
        let icon = match percent {
            0 => Icon::Battery,
            1..=33 => Icon::BatteryLow,
            34..=66 => Icon::BatteryMedium,
            _ => Icon::BatteryFull,
        };
        let color = if percent <= 10 && !charging {
            Color::rgb(241, 117, 104)
        } else {
            WHITE
        };
        icon.draw(&mut self.canvas, bounds, color);
    }

    /// Explanation under the header, above a list. Wraps to as many lines as
    /// it needs, up to four, and leaves room for at least two rows.
    pub fn paragraph(&mut self, text: &str) {
        self.title_gap = 0.;
        let area = self.content;
        let mut font = label(self.em * 0.92, 500, Color::rgb(225, 227, 237));
        font.line_spacing = 1.35;
        // Word wrapping leaves slack at line ends, so allow for a short line.
        let width = self.canvas.text_width(text, font);
        let line = font.size * font.line_spacing;
        let room = ((area.height - self.em * 6.) / line).floor().max(1.);
        font.lines = (width / (area.width * 0.88).max(1.))
            .ceil()
            .clamp(1., 4f32.min(room)) as usize;
        let height = line * font.lines as f32;
        let gap = self.em * 0.6;
        self.canvas
            .text(rect(area.x, area.y + gap, area.width, height), text, font);
        self.reserve_top(gap + height + gap);
    }

    /// Horizontal category strip. Keep a window around the active category;
    /// the shoulder targets always step through the full set.
    pub fn tabs(&mut self, names: &[&str], active: usize, mut action: impl FnMut(usize) -> M) {
        let n = names.len();
        if n == 0 {
            return;
        }
        let active = active.min(n - 1);
        let size = (self.em * 0.91).min(self.viewport.width * 0.0244);
        let area = self.content;
        let gap = self.viewport.height * 0.014 - self.title_gap;
        self.title_gap = 0.;
        self.tabbed = true;
        let y = area.y + gap;
        let height = 2.38 * size;
        let key_size = size * 0.85;
        let key_width = key_size * 1.86;
        for (key, x, index) in [
            ("L", area.x, (active + n - 1) % n),
            ("R", area.x + area.width - key_width, (active + 1) % n),
        ] {
            let bounds = rect(
                x,
                y + (height - 1.42 * key_size) * 0.5,
                key_width,
                1.42 * key_size,
            );
            let radius = key_size * 0.3;
            self.canvas
                .fill(bounds, Color([255, 255, 255, 101]), radius);
            let p = self.pixel;
            self.canvas.fill(
                rect(
                    x + p,
                    bounds.y + p,
                    key_width - 2. * p,
                    bounds.height - 2. * p,
                ),
                Color([31, 35, 46, 230]),
                (radius - p).max(0.),
            );
            self.canvas.text(
                bounds,
                key,
                super::TextStyle {
                    align: TextAlign::Center,
                    ..label(key_size, 750, Color::rgb(238, 241, 246))
                },
            );
            self.canvas
                .target(rect(x, y, key_width, height), action(index), false);
        }
        let available = area.width - 2. * key_width;
        // Bound shaping work even when a host exposes hundreds of systems.
        let count = n.min((available / (size * 4.8)).floor().max(1.) as usize);
        let first = active.saturating_sub(count / 2).min(n - count);
        let font = |index| super::TextStyle {
            align: TextAlign::Center,
            ..if index == active {
                label(size, 650, self.accent)
            } else {
                label(size, 560, Color::rgb(208, 213, 222))
            }
        };
        let widths: Vec<_> = names[first..first + count]
            .iter()
            .enumerate()
            .map(|(i, name)| self.canvas.text_width(name, font(first + i)) + size * 0.8)
            .collect();
        let total = widths.iter().sum::<f32>();
        // Decide before rounding the gaps back into a total: a small error
        // there can force equal cells and truncate a label that fit.
        let natural_gap = (available - total) / (count + 1) as f32;
        let spacing = natural_gap.max(0.2 * size);
        let cells = available - spacing * (count + 1) as f32;
        let mut x = area.x + key_width + spacing;
        self.canvas
            .fill(rect(area.x, y + height, area.width, self.pixel), RULE, 0.);
        for (i, name) in names[first..first + count].iter().enumerate() {
            let index = i + first;
            let width = if natural_gap < spacing {
                cells / count as f32
            } else {
                widths[i]
            };
            if index == active {
                let underline = widths[i].min(width);
                self.canvas.fill(
                    rect(
                        x + (width - underline) * 0.5,
                        y + height - size * 0.13,
                        underline,
                        size * 0.13,
                    ),
                    self.accent,
                    0.,
                );
            }
            self.canvas
                .text(rect(x, y, width, height - 0.13 * size), name, font(index));
            self.canvas.target(
                rect(x - spacing * 0.5, y, width + spacing, height),
                action(index),
                false,
            );
            x += width + spacing;
        }
        // Count the hairline inside the trailing gap so a short display
        // doesn't lose a whole row to the physical pixel.
        self.reserve_top(gap + height + self.viewport.height * 0.021);
    }

    /// Reserve the bottom legend and up to two lines of contextual help.
    pub fn footer<'b>(&mut self, help: &str, hints: impl IntoIterator<Item = Hint<'b, M>>) {
        let area = self.content;
        let mut y = area.y + area.height;
        let size = self.em * 0.87;
        let height = size * 1.32;
        y -= height;
        self.legend(rect(area.x, y, area.width, height), size, hints, false);
        let gap = self.viewport.height * 0.021;
        y -= gap + self.pixel;
        self.canvas
            .fill(rect(area.x, y, area.width, self.pixel), RULE, 0.);

        // The immediate-mode API only sees the selected note. Keep two lines
        // available across a settings tab, even on rows without guidance.
        let stable = self.tabbed && self.style == Style::Settings;
        if stable || !help.is_empty() {
            let size = self.em * 0.81;
            let mut font = label(size, 450, SECONDARY);
            font.line_spacing = 1.32;
            let line = size * font.line_spacing;
            let inset = size * 1.84;
            let width = area.width - inset;
            if help.contains(['\n', '\r']) || self.canvas.text_width(help, font) > width {
                font.lines = 2;
            }
            let height = line * font.lines as f32;
            y -= self.viewport.height * 0.015 + if stable { 2. * line } else { height };
            if !help.is_empty() {
                let icon = size * 1.2;
                Icon::Info.draw(
                    &mut self.canvas,
                    rect(area.x, y + size * 0.06, icon, icon),
                    self.accent,
                );
                self.canvas
                    .text(rect(area.x + inset, y, width, height), help, font);
            }
        }
        if self.style != Style::Pause {
            y -= gap;
        }
        self.content.height = (y - area.y).max(0.);
    }

    pub(super) fn legend<'b>(
        &mut self,
        bounds: Rect,
        size: f32,
        hints: impl IntoIterator<Item = Hint<'b, M>>,
        focus_primary: bool,
    ) {
        let font = label(size, 560, WHITE);
        let gap = (1.35 * size).min(self.viewport.width * 0.025);
        let mut width = 0.;
        let buttons: Vec<_> = hints
            .into_iter()
            .map(|hint| {
                let text = self.canvas.text_width(hint.label, font) + self.pixel * 0.2;
                width += text + size * 1.77 + gap;
                (hint, text)
            })
            .collect();
        // Scale the entire group, never independently truncate a command.
        let factor = (bounds.width / (width - gap).max(1.)).min(1.);
        let size = size * factor;
        let d = size * 1.32;
        let mut end = bounds.x + bounds.width;
        for (i, (hint, text)) in buttons.into_iter().rev().enumerate() {
            let x = end - (text * factor + 1.77 * size);
            let badge = rect(x, bounds.y + (bounds.height - d) * 0.5, d, d);
            self.canvas.fill(badge, WHITE, d * 0.5);
            if let Some(icon) = hint.icon {
                let p = (d - size) * 0.5;
                icon.draw(&mut self.canvas, rect(x + p, badge.y + p, size, size), INK);
            } else {
                self.canvas.text(
                    badge,
                    hint.key,
                    super::TextStyle {
                        align: TextAlign::Center,
                        ..label(size * 0.85, 750, INK)
                    },
                );
            }
            self.canvas.text(
                rect(
                    x + 1.77 * size,
                    bounds.y - size * 0.08,
                    text * factor + self.pixel,
                    bounds.height,
                ),
                hint.label,
                label(size, 560, WHITE),
            );
            self.canvas.target(
                rect(x, bounds.y - size * 0.5, end - x, bounds.height + size),
                hint.action,
                focus_primary && i == 0,
            );
            end = x - gap * factor;
        }
    }
}
