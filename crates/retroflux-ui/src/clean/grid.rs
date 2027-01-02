//! Clean's paged system picker. Only the active page creates artwork and targets.
use super::{Canvas, Color, INK, ListState, Rect, Screen, TextAlign, WHITE, label, rect};
use std::borrow::Cow;

mod art;
mod surface;
pub use art::SystemIcon;

pub struct SystemTile<'a, M> {
    pub name: Cow<'a, str>,
    pub icon: SystemIcon,
    /// No estimate is displayed while the catalog is still counting.
    pub games: Option<usize>,
    pub action: M,
}

/// Input uses the same dimensions that were actually drawn, including
/// after zoom or rotation. Indices refer to the whole collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemGrid {
    pub columns: usize,
    pub rows: usize,
}

impl SystemGrid {
    fn fit(area: Rect) -> Self {
        // Same pitch thresholds as Menu Studio, after removing chrome.
        let (columns, rows) = if area.width < 0.85 * area.height {
            (2, 3)
        } else if area.height >= 0.85 * area.width {
            (3, 3)
        } else if area.width >= 1.8 * area.height {
            (4, 2)
        } else {
            (3, 2)
        };
        Self { columns, rows }
    }

    pub fn capacity(self) -> usize {
        self.columns * self.rows
    }
}

impl<M> Screen<'_, M> {
    /// Call after the library header and footer. `pages` are the L/R actions.
    pub fn systems<'b>(
        &mut self,
        cursor: &mut ListState,
        count: usize,
        pages: [M; 2],
        mut tile: impl FnMut(usize) -> SystemTile<'b, M>,
    ) -> SystemGrid {
        // Replace the list's title and footer insets with Studio's 3cqh margins.
        let margin = self.viewport.height * 0.03;
        let area = rect(
            self.content.x,
            self.content.y - self.title_gap + margin,
            self.content.width,
            self.content.height + self.title_gap + self.viewport.height * 0.021 - 2. * margin,
        );
        let grid = SystemGrid::fit(area);
        let size = grid.capacity();
        cursor.fit(count, size);
        let Some(index) = cursor.selected() else {
            return grid;
        };
        let page = index / size;
        if count > size {
            self.page_keys(page + 1, count.div_ceil(size), pages);
        }
        let start = page * size;
        let len = (count - start).min(size);
        let gap = (area.width * 0.0235).min(area.height * 0.04);
        let pitch =
            ((area.width + gap) / grid.columns as f32).min((area.height + gap) / grid.rows as f32);
        let side = (pitch - gap).max(0.);
        let em = (self.em * 1.22).min(side * 0.15);
        let x = area.x + (area.width + gap - pitch * len.min(grid.columns) as f32) * 0.5;
        let y = area.y + (area.height + gap - pitch * len.div_ceil(grid.columns) as f32) * 0.5;
        for offset in 0..len {
            let bounds = rect(
                x + (offset % grid.columns) as f32 * pitch,
                y + (offset / grid.columns) as f32 * pitch,
                side,
                side,
            );
            let selected = start + offset == index;
            let item = tile(start + offset);
            surface::draw(
                &mut self.canvas,
                bounds,
                em,
                selected.then_some(self.accent),
            );
            art::draw(&mut self.canvas, bounds, item.icon, self.accent, em);
            self.tile_labels(bounds, em, &item.name, item.games);
            self.canvas.target(bounds, item.action, selected);
        }
        grid
    }

    fn tile_labels(&mut self, tile: Rect, em: f32, name: &str, games: Option<usize>) {
        let mut title = label(em, 630, WHITE);
        title.align = TextAlign::Center;
        title.line_spacing = 1.12;
        // Preserve the distinguishing suffix on names like “Neo Geo CD JP”.
        // Only scale the title; keep counts and pads aligned across the page.
        let natural = self.canvas.text_width(name, title).max(self.pixel);
        title.size *= (tile.width * 0.90 / natural).clamp(0.76, 1.);
        let width = tile.width * 0.94;
        let x = tile.x + (tile.width - width) * 0.5;
        let center = tile.y + tile.height * 0.775;
        let y = center - em * 1.07;
        self.canvas.text(rect(x, y, width, em * 1.12), name, title);
        if let Some(n) = games {
            let mut style = label(em * 0.75, 470, Color([255, 255, 255, 186]));
            style.align = TextAlign::Center;
            style.tracking = -0.015;
            style.line_spacing = 1.12;
            let text = if n == 1 {
                "1 game".to_owned()
            } else {
                format!("{n} games")
            };
            self.canvas
                .text(rect(x, y + em * 1.3, width, em * 0.84), &text, style);
        }
    }

    fn page_keys(&mut self, current: usize, total: usize, [prev, next]: [M; 2]) {
        let text = format!("{current} / {total}");
        let mut size = self.em * 0.87;
        let mut font = label(size, 600, WHITE);
        let width = self.canvas.text_width(&text, font) + self.pixel;
        let scale = (self.content.width * 0.43 / (width + size * 4.82)).min(1.);
        let center = self.viewport.height * (1. - 0.033) - size * 0.66;
        size *= scale;
        font.size = size;
        font.align = TextAlign::Center;
        let height = size * 1.32;
        let y = center - height * 0.5;
        let x = self.content.x;
        self.canvas
            .text(rect(x + size * 2.41, y, width * scale, height), &text, font);
        let right = x + size * 3.16 + width * scale;
        for (x, key, action) in [(x, "L", prev), (right, "R", next)] {
            let bounds = rect(x, y, size * 1.66, height);
            self.canvas.fill(bounds, WHITE, size * 0.255);
            let mut key_style = label(size * 0.85, 750, INK);
            key_style.align = TextAlign::Center;
            self.canvas.text(bounds, key, key_style);
            self.canvas.target(
                rect(x - size * 0.35, y - size * 0.5, size * 2.36, height + size),
                action,
                false,
            );
        }
    }
}

// Three separable box filters approximate a Gaussian. Pick the mix of adjacent
// integer radii by their variances, and transpose on each pass for locality.
fn blur(mask: &mut [u8], width: usize, sigma: f32) {
    let height = mask.len() / width;
    let mut scratch = vec![0; mask.len()];
    let r = ((sigma * sigma + 0.25).sqrt() - 0.5).floor() as usize;
    let bigger = ((sigma * sigma - (r * (r + 1)) as f32) * 1.5 / (r + 1) as f32).round() as usize;
    for pass in 0..3 {
        let radius = r + usize::from(pass < bigger);
        if radius == 0 {
            continue;
        }
        let filter = |src: &[u8], dst: &mut [u8], w: usize, h: usize| {
            let span = (radius * 2 + 1) as u32;
            for (y, row) in src.chunks_exact(w).enumerate() {
                let mut sum: u32 = row[..radius.min(w)].iter().copied().map(u32::from).sum();
                for x in 0..w {
                    if x + radius < w {
                        sum += u32::from(row[x + radius]);
                    }
                    dst[x * h + y] = ((sum + span / 2) / span) as u8;
                    if x >= radius {
                        sum -= u32::from(row[x - radius]);
                    }
                }
            }
        };
        filter(mask, &mut scratch, width, height);
        filter(&scratch, mask, height, width);
    }
}
