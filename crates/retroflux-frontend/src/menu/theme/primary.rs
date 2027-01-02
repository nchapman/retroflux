//! Visible-range geometry from ES-DE's primary components at 0b2897d.
//! Don't build one widget, string or texture handle per game.
mod carousel;
use carousel::Card;
use retroflux_theme::Element;
use retroflux_ui::{ListState, Rect, TextAlign, TextStyle};

use super::data::Page;
use super::layers::{Fit, align, letter_case};
use super::scenes::Scenes;
use super::{NavigationMode, Painter, alpha, color};

fn scaled(rect: Rect, scale: f32) -> Rect {
    Rect {
        x: rect.x + rect.width * (1. - scale) / 2.,
        y: rect.y + rect.height * (1. - scale) / 2.,
        width: rect.width * scale,
        height: rect.height * scale,
    }
}

struct Items<'a> {
    page: &'a Page<'a>,
    selected: usize,
    e: &'a Element,
    bounds: Rect,
}

impl Painter<'_> {
    pub(super) fn primary(
        &mut self,
        e: &Element,
        page: &Page<'_>,
        selected: usize,
        cursor: &mut ListState,
        scenes: &mut Scenes,
        offset: f32,
    ) -> NavigationMode {
        let carousel = e.kind == "carousel";
        let (pos, size) = if carousel {
            ([0., 0.38378], [1., 0.2324])
        } else {
            ([0., 0.1], [1., 0.8])
        };
        let bounds = self.place(
            e,
            self.dimensions(e.pair("size").unwrap_or(size).map(|x| x.clamp(0.05, 1.))),
            pos,
        );
        let items = Items {
            page,
            selected,
            e,
            bounds,
        };
        self.canvas.set_clip(Some(bounds));
        let mode = match e.kind.as_str() {
            "carousel" => self.carousel(&items, cursor, scenes, offset),
            "grid" => self.grid(&items, cursor, scenes),
            _ => self.list(&items, cursor),
        };
        // Selected-last grid painting, carousel stacking and repeated wrapped
        // cards must not change demand when the visible set is unchanged.
        self.visible_rows.sort_unstable();
        self.visible_rows.dedup();
        self.canvas.set_clip(None);
        mode
    }

    fn list(&mut self, items: &Items<'_>, cursor: &mut ListState) -> NavigationMode {
        let Items {
            e,
            bounds,
            page,
            selected,
        } = *items;
        let size = self.font_size(e, 0.045);
        let step = size * e.float("lineSpacing").unwrap_or(1.5).clamp(0.5, 3.);
        let rows = (((bounds.height + (step - size) / 2.) / step).floor() as usize).clamp(1, 128);
        cursor.fit(page.len(), rows);
        let first = selected
            .saturating_sub(rows / 2)
            .min(page.len().saturating_sub(rows));
        let margin = e.float("horizontalMargin").unwrap_or(0.).clamp(0., 0.49) * self.width;
        let [left, right] = e
            .pair("selectedBackgroundMargins")
            .unwrap_or_default()
            .map(|v| v * self.width);
        let normal = e.color("primaryColor").unwrap_or(0xffffffff);
        let highlight = e.color("selectedColor").unwrap_or(normal);
        let align = align(e.string("horizontalAlignment"));
        let selector = Rect {
            x: bounds.x + e.float("selectorHorizontalOffset").unwrap_or(0.) * self.width,
            y: bounds.y
                + (selected - first) as f32 * step
                + e.float("selectorVerticalOffset").unwrap_or(0.) * self.height,
            width: e
                .float("selectorWidth")
                .map_or(bounds.width, |w| w * self.width),
            height: e
                .float("selectorHeight")
                .map_or(size * 1.5, |h| h * self.height),
        };
        self.canvas.set_clip(None);
        let tint = e.color("selectorColor").unwrap_or(0x333333ff);
        if !self.icon(e.path("selectorImagePath"), selector, tint) {
            self.canvas.fill(selector, color(tint), 0.);
        }
        self.canvas.set_clip(Some(Rect {
            x: bounds.x - left,
            width: bounds.width + left + right,
            ..bounds
        }));
        for index in first..(first + rows).min(page.len()) {
            let active = index == selected;
            let folder = !page.systems() && page.folder(index);
            let fg = match (active, folder) {
                (true, true) => e.color("selectedSecondaryColor").unwrap_or(highlight),
                (true, false) => highlight,
                (false, true) => e.color("secondaryColor").unwrap_or(normal),
                _ => normal,
            };
            let style = TextStyle {
                size,
                font: e.path("fontPath"),
                align,
                color: color(fg),
                ..Default::default()
            };
            let row = Rect {
                y: bounds.y + (index - first) as f32 * step,
                height: step,
                ..bounds
            };
            let label = Rect {
                x: row.x + margin,
                width: row.width - 2. * margin,
                height: size * 1.5,
                ..row
            };
            let name = letter_case(page.name(index), e);
            if active
                && let Some(bg) = folder
                    .then(|| e.color("selectedSecondaryBackgroundColor"))
                    .flatten()
                    .or_else(|| e.color("selectedBackgroundColor"))
            {
                let width = self.canvas.text_width(&name, style).min(label.width);
                let offset = match align {
                    TextAlign::Left => 0.,
                    TextAlign::Center => 0.5,
                    TextAlign::Right => 1.,
                };
                let rect = Rect {
                    x: selector.x + margin + offset * (label.width - width) - left,
                    width: width + left + right,
                    ..selector
                };
                self.canvas.fill(
                    rect,
                    color(bg),
                    e.float("selectedBackgroundCornerRadius").unwrap_or(0.) * self.width,
                );
            }
            self.canvas.text(label, &name, style);
            if matches!(page, Page::Library(..)) && self.canvas.visible(row) {
                self.visible_rows.push(index);
            }
            self.canvas.target(row, page.action(index), active);
        }
        NavigationMode::List
    }

    fn grid(
        &mut self,
        items: &Items<'_>,
        cursor: &mut ListState,
        scenes: &mut Scenes,
    ) -> NavigationMode {
        let Items {
            e,
            bounds,
            page,
            selected,
        } = *items;
        let [x, y] = e.pair("itemSize").unwrap_or([0.15, 0.25]);
        let [mut w, mut h] = self.dimensions([x, y].map(|v| v.clamp(0.05, 1.)));
        if x == 0. {
            w = h;
        } else if y == 0. {
            h = w;
        }
        let scale = e.float("itemScale").unwrap_or(1.05).clamp(0.5, 2.);
        let inward = e.boolean("scaleInwards").unwrap_or(false);
        let margin = if inward {
            0.
        } else {
            (scale - 1.).max(0.) * 0.5
        };
        // A single specified spacing axis defines a square pixel gap.
        let [gx, gy] = if let Some(spacing) = e.pair("itemSpacing") {
            match self.dimensions(spacing.map(|v| v.clamp(0., 0.1))) {
                [0., gap] | [gap, 0.] => [gap; 2],
                gaps => gaps,
            }
        } else {
            [w, h].map(|side| side * (scale - 1.).max(0.) * 0.5)
        };
        let cols = (((bounds.width - 2. * w * margin + gx) / (w + gx) + 0.00001).floor() as usize)
            .clamp(1, 32);
        let capacity = (bounds.height - 2. * h * margin + gy) / (h + gy);
        let rows = (capacity.floor() as usize).clamp(1, 32);
        cursor.fit(page.len(), rows * cols);
        let start = (selected / cols)
            .saturating_sub(rows / 2)
            .min(page.len().div_ceil(cols).saturating_sub(rows));
        let visible =
            rows + usize::from(e.boolean("fractionalRows") == Some(true) && capacity.fract() > 0.);
        let range = start * cols..((start + visible) * cols).min(page.len());
        for index in range.filter(|&i| i != selected).chain([selected]) {
            let active = index == selected;
            let cell = Rect {
                x: bounds.x + w * margin + (index % cols) as f32 * (w + gx),
                y: bounds.y + h * margin + (index / cols - start) as f32 * (h + gy),
                width: w,
                height: h,
            };
            let mut tile = if active { scaled(cell, scale) } else { cell };
            if inward && active {
                tile.x = tile.x.clamp(
                    bounds.x,
                    (bounds.x + bounds.width - tile.width).max(bounds.x),
                );
                tile.y = tile.y.clamp(
                    bounds.y,
                    (bounds.y + bounds.height - tile.height).max(bounds.y),
                );
            }
            self.tile(items, index, Card::grid(tile, active), scenes);
            self.canvas.target(cell, page.action(index), active);
        }
        NavigationMode::Grid(cols)
    }

    fn tile(&mut self, items: &Items<'_>, index: usize, card: Card, scenes: &mut Scenes) {
        let Items {
            page, e, bounds, ..
        } = *items;
        let tile = card.rect;
        let active = index == items.selected;
        if tile.intersect(bounds).is_none() && card.degrees == 0. && !card.reflect {
            return;
        }
        if matches!(page, Page::Library(..)) && self.canvas.visible(tile) {
            self.visible_rows.push(index);
        }
        let carousel = e.kind == "carousel";
        let dim = e
            .float("unfocusedItemOpacity")
            .unwrap_or(if carousel { 0.5 } else { 1. })
            .clamp(0., 1.);
        let opacity = dim + (1. - dim) * card.focus;
        let tint = |normal, selected, default| {
            alpha(
                if active { e.color(selected) } else { None }
                    .or_else(|| e.color(normal))
                    .unwrap_or(default),
                opacity,
            )
        };
        if !carousel {
            let bg = scaled(tile, e.float("backgroundRelativeScale").unwrap_or(1.));
            let bg_color = alpha(
                e.color("backgroundColor")
                    .unwrap_or(if e.path("backgroundImage").is_some() {
                        u32::MAX
                    } else {
                        0
                    }),
                opacity,
            );
            if !self.icon(e.path("backgroundImage"), bg, bg_color) {
                self.canvas.fill(
                    bg,
                    color(bg_color),
                    e.float("backgroundCornerRadius").unwrap_or(0.) * self.width,
                );
            }
            if active && (e.color("selectorColor").is_some() || e.path("selectorImage").is_some()) {
                let selector = scaled(tile, e.float("selectorRelativeScale").unwrap_or(1.));
                let c = e.color("selectorColor").unwrap_or(u32::MAX);
                if !self.icon(e.path("selectorImage"), selector, c) {
                    self.canvas.fill(
                        selector,
                        color(c),
                        e.float("selectorCornerRadius").unwrap_or(0.) * self.width,
                    );
                }
            }
        }
        let neighbor;
        let source = if page.systems() && !active {
            // Never borrow the selected system's artwork for a pending tile.
            neighbor = page.scene_key(index).and_then(|key| scenes.get(&key));
            neighbor.as_ref().map(|s| &s.layers[s.primary])
        } else {
            Some(e)
        };
        let area = scaled(
            tile,
            e.float("imageRelativeScale").unwrap_or(1.).clamp(0.2, 1.),
        );
        let size = [area.width, area.height];
        // Cache the largest requested raster for every frame of the tween,
        // not a different bitmap for each fractional position and opacity.
        let target = self.pixels(
            card.raster
                .map(|v| v * e.float("imageRelativeScale").unwrap_or(1.).clamp(0.2, 1.)),
        );
        let image_color = active
            .then(|| e.color("imageSelectedColor"))
            .flatten()
            .or_else(|| e.color("imageColor"))
            .unwrap_or(u32::MAX);
        let nearest = e.string("imageInterpolation") == Some("nearest");
        let mut raster = super::assets::Raster::new(target, image_color, nearest);
        raster.contain = !matches!(e.string("imageFit"), Some("cover" | "fill"));
        raster.end = active
            .then(|| e.color("imageSelectedColorEnd"))
            .flatten()
            .or_else(|| e.color("imageColorEnd"));
        raster.vertical = active
            .then(|| e.string("imageSelectedGradientType"))
            .flatten()
            .or_else(|| e.string("imageGradientType"))
            == Some("vertical");
        raster.saturation = e.float("imageSaturation").unwrap_or(1.).clamp(0., 1.);
        if !active {
            raster.saturation *= e
                .float("unfocusedItemSaturation")
                .unwrap_or(1.)
                .clamp(0., 1.);
        }
        raster.brightness = e.float("imageBrightness").unwrap_or(0.).clamp(-2., 2.);
        raster.radius =
            e.float("imageCornerRadius").unwrap_or(0.).clamp(0., 0.5) * self.width * self.scale;
        let media = self.media(e, page, index, raster);
        #[cfg(feature = "artwork-bench")]
        if media.is_some()
            && self.canvas.visible(tile)
            && let Some(report) = crate::menu::ARTWORK_BOUND.get()
        {
            report(index);
        }
        let image = media.or_else(|| {
            let fallback = if page.folder(index) && !page.systems() {
                "defaultFolderImage"
            } else {
                "defaultImage"
            };
            ["staticImage", fallback].iter().find_map(|k| {
                let path = source?.path(k)?;
                self.assets.request(path, raster)
            })
        });
        if let Some(b) = image {
            let fit = match e.string("imageFit") {
                Some("fill") => Fit::Exact,
                Some("cover") => Fit::Cover(e.pair("imageCropPos").unwrap_or([0.5; 2])),
                _ => Fit::Contain,
            };
            let [width, height] = fit.size(size, &b, self.scale);
            let [cx, cy] = match fit {
                Fit::Cover(pos) => pos.map(|v| v.clamp(0., 1.)),
                Fit::Contain if carousel => match e.string("type") {
                    Some("vertical" | "verticalWheel") => [
                        match e.string("itemHorizontalAlignment") {
                            Some("left") => 0.,
                            Some("right") => 1.,
                            _ => 0.5,
                        },
                        0.5,
                    ],
                    _ => [
                        0.5,
                        match e.string("itemVerticalAlignment") {
                            Some("top") => 0.,
                            Some("bottom") => 1.,
                            _ => 0.5,
                        },
                    ],
                },
                _ => [0.5; 2],
            };
            // Snap local image geometry before translating the carousel, like
            // ES-DE ImageComponent::updateVertices. Rounding the two screen
            // edges separately can resize a moving card by one pixel.
            let local = |v: f32| {
                if carousel && matches!(fit, Fit::Contain) {
                    (v * self.scale).round() / self.scale
                } else {
                    v
                }
            };
            let rect = Rect {
                x: area.x + local((area.width - width) * cx),
                y: area.y + local((area.height - height) * cy),
                width: local(width),
                height: local(height),
            };
            if let Fit::Cover(_) = fit {
                self.canvas
                    .set_clip(Some(area.intersect(bounds).unwrap_or_default()));
            }
            self.canvas.transformed_image(
                rect,
                b.width,
                b.height,
                b.pixels.clone(),
                retroflux_ui::ImageTransform {
                    degrees: card.degrees,
                    opacity: [opacity; 2],
                    ..Default::default()
                },
            );
            self.canvas.set_clip(Some(bounds));
            if card.reflect {
                let strength = opacity * e.float("reflectionsOpacity").unwrap_or(0.5).clamp(0., 1.);
                let falloff = e.float("reflectionsFalloff").unwrap_or(1.).clamp(0., 1.);
                let mirror = Rect {
                    y: if matches!(fit, Fit::Cover(_)) {
                        2. * (area.y + area.height) - rect.y - rect.height
                    } else {
                        rect.y + rect.height
                    },
                    ..rect
                };
                if matches!(fit, Fit::Cover(_)) {
                    let mirror_area = Rect {
                        y: area.y + area.height,
                        ..area
                    };
                    self.canvas
                        .set_clip(Some(mirror_area.intersect(bounds).unwrap_or_default()));
                }
                self.canvas.transformed_image(
                    mirror,
                    b.width,
                    b.height,
                    b.pixels,
                    retroflux_ui::ImageTransform {
                        degrees: -card.degrees,
                        opacity: [strength, strength * (1. - falloff)],
                        flip_y: true,
                        ..Default::default()
                    },
                );
                self.canvas.set_clip(Some(bounds));
            }
        } else {
            let label = scaled(
                tile,
                e.float("textRelativeScale").unwrap_or(1.).clamp(0.1, 1.),
            );
            let bg = tint("textBackgroundColor", "textSelectedBackgroundColor", 0);
            self.canvas.fill(
                label,
                color(bg),
                e.float("textBackgroundCornerRadius").unwrap_or(0.) * self.width,
            );
            let style = TextStyle {
                size: self.font_size(e, 0.045),
                font: e.path("fontPath"),
                align: TextAlign::Center,
                color: color(tint("textColor", "textSelectedColor", u32::MAX)),
                ..Default::default()
            };
            let name = source
                .and_then(|s| s.string("text"))
                .map_or_else(|| page.name(index), Into::into);
            self.canvas.text(label, &letter_case(name, e), style);
        }
    }
}
