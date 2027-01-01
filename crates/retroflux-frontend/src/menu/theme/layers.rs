use std::borrow::Cow;
use std::path::Path;

use retroflux_theme::Element;
use retroflux_ui::{Rect, TextAlign, TextStyle};

use super::super::browser_view::rating;
use super::assets::{Bitmap, Raster};
use super::data::{Key, Page};
use super::scroll::Scroll;
use super::{Painter, alpha, color};

pub(super) fn letter_case<'a>(s: Cow<'a, str>, e: &Element) -> Cow<'a, str> {
    match e.string("letterCase") {
        Some("uppercase") => s.to_uppercase().into(),
        Some("lowercase") => s.to_lowercase().into(),
        Some("capitalize") => {
            let mut result = String::with_capacity(s.len());
            let mut start = true;
            for c in s.chars() {
                if start {
                    result.extend(c.to_uppercase());
                } else {
                    result.push(c);
                }
                start = c.is_whitespace();
            }
            result.into()
        }
        _ => s,
    }
}

pub(super) fn align(name: Option<&str>) -> TextAlign {
    match name {
        Some("center") => TextAlign::Center,
        Some("right") => TextAlign::Right,
        _ => TextAlign::Left,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Fit {
    Exact,
    Contain,
    Cover([f32; 2]),
}

impl Fit {
    pub fn size(self, [w, h]: [f32; 2], b: &Bitmap, scale: f32) -> [f32; 2] {
        if w == 0. && h == 0. {
            return [b.width as f32 / scale, b.height as f32 / scale];
        }
        if w == 0. {
            return [h * b.aspect, h];
        }
        if h == 0. {
            return [w, w / b.aspect];
        }
        if matches!(self, Self::Exact) {
            return [w, h];
        }
        if (w / h > b.aspect) == matches!(self, Self::Contain) {
            [h * b.aspect, h]
        } else {
            [w, w / b.aspect]
        }
    }
}

impl Painter<'_> {
    pub(super) fn font_size(&self, e: &Element, default: f32) -> f32 {
        (e.float("fontSize").unwrap_or(default).clamp(0.001, 1.5) * self.width.min(self.height))
            .max(3. / self.scale)
    }

    pub(super) fn layer(
        &mut self,
        e: &Element,
        page: &Page<'_>,
        index: usize,
        key: &Key,
        counts: Option<retroflux_browser::Counts>,
        scroll: &mut Scroll,
    ) {
        let metadata = page.metadata(index);
        if !key.systems
            && metadata.is_some_and(retroflux_library::Metadata::is_suppressed)
            && (e.boolean("metadataElement") == Some(true)
                || matches!(e.kind.as_str(), "rating" | "badges" | "datetime")
                || e.string("metadata").is_some_and(|field| {
                    !matches!(
                        field,
                        "systemName"
                            | "systemFullname"
                            | "sourceSystemName"
                            | "sourceSystemFullname"
                            | "customCollectionNameGrouped"
                            | "customCollectionNameGames"
                    )
                }))
        {
            return;
        }
        match e.kind.as_str() {
            "image" => self.image_layer(e, page, index),
            "animation" | "video" => self.moving_layer(e, page, index),
            "datetime" | "text" | "gamelistinfo" => {
                let text = if e.kind == "gamelistinfo" {
                    counts.map(|counts| {
                        let mut label = quantity(counts.games, "game");
                        if key.id != "favorites" {
                            label.push_str(&format!("  ★ {}", counts.favorites));
                        }
                        if matches!(page, Page::Library(browser, _) if browser.depth() > 1) {
                            label.insert_str(0, "▸  ");
                        }
                        Cow::Owned(label)
                    })
                } else if let Some(field) = e.string("systemdata") {
                    match field {
                        "name" => Some(key.id.as_str().into()),
                        "fullname" => Some(key.name.as_str().into()),
                        _ => counts
                            .and_then(|c| game_count(key, c, field))
                            .map(Cow::Owned),
                    }
                } else if let Some(field) = e.string("metadata") {
                    if key.systems {
                        None
                    } else {
                        match field {
                            "manual" => self
                                .manual(page, index)
                                .map(|m| if m { "yes" } else { "no" }.into()),
                            "releasedate" | "lastplayed" if e.kind == "datetime" => {
                                Some(datetime(e, field, metadata.and_then(|m| m.get(field))).into())
                            }
                            _ => page.binding(key, index, field),
                        }
                    }
                } else {
                    e.string("text").map(Cow::Borrowed)
                };
                let default = e
                    .string("defaultValue")
                    .map(|s| if s == ":space:" { " " } else { s });
                let text = match e.string("metadata") {
                    Some("developer" | "publisher" | "genre" | "players" | "playtime")
                        if default.is_some() =>
                    {
                        text.filter(|v| v != "unknown")
                    }
                    _ => text,
                };
                if let Some(value) = text.or_else(|| default.map(Cow::Borrowed)) {
                    let value = letter_case(Cow::Borrowed(scroll.bounded(&value)), e);
                    self.label(e, &value, scroll);
                }
            }
            "rating" if !key.systems => self.stars(e, metadata.map_or(0., rating)),
            "badges" => self.badges(e, page, index),
            _ => (),
        }
    }

    fn label(&mut self, e: &Element, value: &str, scroll: &mut Scroll) {
        let size = self.font_size(e, 0.045);
        let line_spacing = e.float("lineSpacing").unwrap_or(1.5).clamp(0.5, 3.);
        let line = size * line_spacing;
        let [mut w, mut h] = self.dimensions(e.pair("size").unwrap_or_default());
        let opacity = e.float("opacity").unwrap_or(1.);
        let mut style = TextStyle {
            size,
            line_spacing,
            font: e.path("fontPath"),
            align: align(e.string("horizontalAlignment")),
            color: color(alpha(e.color("color").unwrap_or(u32::MAX), opacity)),
            ..Default::default()
        };
        let container = w * self.scale >= 1.
            && e.boolean("container")
                .unwrap_or(e.string("metadata") == Some("description"));
        let horizontal = e.string("containerType") == Some("horizontal");
        if w == 0. {
            w = self.canvas.text_width(value, style).ceil();
        }
        if h == 0. {
            h = line;
        }
        if !horizontal {
            style.lines = ((h / line).floor() as usize).clamp(1, 64);
        }
        let mut bounds = self.place(e, [w, h], [0.; 2]);
        if let Some(bg) = e.color("backgroundColor") {
            self.canvas.fill(bounds, color(alpha(bg, opacity)), 0.);
        }
        if style.color.0[3] == 0
            || self.screen().intersect(bounds).is_none()
            || value.trim().is_empty()
        {
            return;
        }
        if container && !horizontal && scroll.vertical(self, e, bounds, value, style) {
            return;
        }
        if style.lines == 1 || self.canvas.text_width(value, style) <= w {
            let dy = (h - line).max(0.);
            match e.string("verticalAlignment") {
                Some("top") => bounds.height -= dy,
                Some("bottom") => {
                    bounds.y += dy;
                    bounds.height -= dy;
                }
                _ => (),
            }
        }
        if !container || !horizontal || !scroll.horizontal(self, e, bounds, value, style) {
            self.canvas.text(bounds, value, style);
        }
    }

    pub(super) fn media(
        &mut self,
        e: &Element,
        page: &Page<'_>,
        index: usize,
        raster: Raster,
    ) -> Option<Bitmap> {
        e.string("imageType")?
            .split(|c: char| c == ',' || c.is_whitespace())
            .find_map(|kind| {
                if matches!(kind, "manual" | "video") {
                    return None;
                }
                self.assets
                    .media(page.source(index)?.0, page.media(index, kind)?, raster)
            })
    }

    // A missing axis depends on the decoded aspect. Rotation and an external
    // origin can also bring a nominally offscreen image into the viewport.
    fn outside(&self, e: &Element, size: [f32; 2]) -> bool {
        !size.contains(&0.)
            && e.float("rotation").unwrap_or(0.) == 0.
            && e.pair("origin")
                .unwrap_or_default()
                .into_iter()
                .all(|v| (0.0..=1.).contains(&v))
            && self
                .place(e, size, [0.; 2])
                .intersect(self.screen())
                .is_none()
    }

    fn moving_layer(&mut self, e: &Element, page: &Page<'_>, index: usize) {
        use super::media::Display;
        let opacity = e.float("opacity").unwrap_or(1.).clamp(0., 1.);
        if opacity == 0. {
            return;
        }
        let (size, fit) = if let Some(size) = e.pair("size") {
            (size, Fit::Exact)
        } else if let Some(size) = e.pair("maxSize") {
            (size, Fit::Contain)
        } else if let Some(size) = e.pair("cropSize") {
            (size, Fit::Cover(e.pair("cropPos").unwrap_or([0.5; 2])))
        } else {
            (
                e.pair("imageMaxSize")
                    .or_else(|| e.pair("imageSize"))
                    .unwrap_or_default(),
                Fit::Contain,
            )
        };
        let size = self.dimensions(size);
        if self.outside(e, size) {
            if e.kind == "video" {
                self.image_layer(e, page, index);
            }
            return;
        }
        let mut raster = Raster::new(
            self.pixels(size),
            e.color("color").unwrap_or(u32::MAX),
            false,
        );
        raster.end = e.color("colorEnd");
        raster.vertical = e.string("gradientType") == Some("vertical");
        raster.saturation = e.float("saturation").unwrap_or(1.).clamp(0., 1.);
        raster.brightness = e.float("brightness").unwrap_or(0.).clamp(-2., 2.);
        raster.radius = e
            .float("videoCornerRadius")
            .or_else(|| e.float("cornerRadius"))
            .unwrap_or(0.)
            .clamp(0., 0.5)
            * self.width
            * self.scale;
        match self.playback.display(e, page, index, raster, self.now) {
            Display::Still if e.kind == "video" => self.image_layer(e, page, index),
            Display::Still | Display::Blank => (),
            Display::Moving(b, fade) => {
                if fade < 1. && e.string("fadeInType") != Some("transparent") {
                    let area = self.place(
                        e,
                        if matches!(fit, Fit::Cover(_)) {
                            size
                        } else {
                            fit.size(size, &b, self.scale)
                        },
                        [0.; 2],
                    );
                    self.canvas
                        .fill(area, color(alpha(0x000000ff, opacity)), 0.);
                }
                self.bitmap(e, b, size, fit, opacity * fade);
            }
        }
    }

    fn image_layer(&mut self, e: &Element, page: &Page<'_>, index: usize) {
        // VideoComponent::applyTheme sizes the still independently of the
        // movie. Don't let a movie's exact size override a contained cover.
        let geometry = |size, max, crop, pos| {
            e.pair(size)
                .map(|s| (s, Fit::Exact))
                .or_else(|| e.pair(max).map(|s| (s, Fit::Contain)))
                .or_else(|| {
                    e.pair(crop)
                        .map(|s| (s, Fit::Cover(e.pair(pos).unwrap_or([0.5; 2]))))
                })
        };
        let (size, fit) = geometry("imageSize", "imageMaxSize", "imageCropSize", "imageCropPos")
            .or_else(|| geometry("size", "maxSize", "cropSize", "cropPos"))
            .unwrap_or(([0.; 2], Fit::Contain));
        let size = self.dimensions(size);
        if e.float("opacity").unwrap_or(1.) <= 0. || self.outside(e, size) {
            return;
        }
        let target = self.pixels(size);
        let nearest = e.string("interpolation") == Some("nearest");
        let tint = alpha(
            e.color("color").unwrap_or(u32::MAX),
            e.float("opacity").unwrap_or(1.),
        );
        let mut raster = Raster::new(target, tint, nearest);
        raster.contain = matches!(fit, Fit::Contain);
        raster.end = e
            .color("colorEnd")
            .map(|c| alpha(c, e.float("opacity").unwrap_or(1.)));
        raster.vertical = e.string("gradientType") == Some("vertical");
        raster.saturation = e.float("saturation").unwrap_or(1.).clamp(0., 1.);
        raster.brightness = e.float("brightness").unwrap_or(0.).clamp(-2., 2.);
        raster.radius = e
            .float("cornerRadius")
            .or_else(|| e.float("imageCornerRadius"))
            .unwrap_or(0.)
            .clamp(0., 0.5)
            * self.width
            * self.scale;
        raster.flip = ["flipHorizontal", "flipVertical"].map(|key| e.boolean(key) == Some(true));
        if e.boolean("tile") == Some(true) {
            raster.tile =
                Some(self.pixels(self.dimensions(e.pair("tileSize").unwrap_or_default())));
        }
        let image = self.media(e, page, index, raster).or_else(|| {
            let keys = if e.kind == "video" {
                &["defaultImage"][..]
            } else {
                &["path", "default"][..]
            };
            keys.iter()
                .find_map(|k| self.assets.request(e.path(k)?, raster))
        });
        let Some(b) = image else {
            return;
        };
        self.bitmap(e, b, size, fit, 1.);
    }

    fn bitmap(&mut self, e: &Element, b: Bitmap, size: [f32; 2], fit: Fit, opacity: f32) {
        let dimensions = fit.size(size, &b, self.scale);
        let mut bounds = self.place(e, dimensions, [0.; 2]);
        if let Fit::Cover(pos) = fit {
            let clip = self.place(e, size, [0.; 2]);
            bounds.x = clip.x + (clip.width - bounds.width) * pos[0].clamp(0., 1.);
            bounds.y = clip.y + (clip.height - bounds.height) * pos[1].clamp(0., 1.);
            self.canvas.set_clip(Some(clip));
        }
        let degrees = e.float("rotation").unwrap_or(0.);
        if let Ok(rgba) = b.pixels.as_ref().try_into()
            && degrees == 0.
            && opacity == 1.
        {
            self.canvas.fill(
                bounds,
                retroflux_ui::Color(rgba),
                e.float("cornerRadius").unwrap_or(0.) * self.width,
            );
        } else {
            self.canvas.transformed_image(
                bounds,
                b.width,
                b.height,
                b.pixels,
                retroflux_ui::ImageTransform {
                    degrees,
                    origin: e.pair("rotationOrigin").unwrap_or([0.5; 2]),
                    opacity: [opacity; 2],
                    flip_y: false,
                },
            );
        }
        self.canvas.set_clip(None);
    }

    pub(super) fn icon(&mut self, path: Option<&Path>, bounds: Rect, tint: u32) -> bool {
        let target = self.pixels([bounds.width, bounds.height]);
        let Some(b) = path.and_then(|path| self.assets.get(path, target, tint, false)) else {
            return false;
        };
        self.canvas.image(bounds, b.width, b.height, b.pixels);
        true
    }

    fn symbol(&mut self, path: Option<&Path>, bounds: Rect, tint: u32, fallback: &str) {
        if !self.icon(path, bounds, tint) {
            self.canvas.text(
                bounds,
                fallback,
                TextStyle {
                    size: bounds.height * 0.8,
                    line_spacing: 1.,
                    align: TextAlign::Center,
                    color: color(tint),
                    ..Default::default()
                },
            );
        }
    }

    fn stars(&mut self, e: &Element, score: f32) {
        if score == 0. && e.boolean("hideIfZero") == Some(true) {
            return;
        }
        let [w, h] = self.dimensions(e.pair("size").unwrap_or([0., 0.05]));
        let side = if h > 0. { h } else { w / 5. };
        let mut bounds = self.place(e, [side * 5., side], [0.; 2]);
        let tint = alpha(
            e.color("color").unwrap_or(u32::MAX),
            e.float("opacity").unwrap_or(1.),
        );
        bounds.width = side;
        for i in 0..5 {
            let filled = (score - i as f32).clamp(0., 1.) * side;
            let start = if e.boolean("overlay") == Some(false) {
                filled
            } else {
                0.
            };
            if start < side {
                self.canvas.set_clip(Some(Rect {
                    x: bounds.x + start,
                    width: side - start,
                    ..bounds
                }));
                self.symbol(e.path("unfilledPath"), bounds, tint, "☆");
            }
            if filled > 0. {
                self.canvas.set_clip(Some(Rect {
                    width: filled,
                    ..bounds
                }));
                self.symbol(e.path("filledPath"), bounds, tint, "★");
            }
            bounds.x += side;
        }
        self.canvas.set_clip(None);
    }

    fn manual(&mut self, page: &Page<'_>, index: usize) -> Option<bool> {
        self.assets.manual(page.media(index, "manual")?)
    }

    fn badges(&mut self, e: &Element, page: &Page<'_>, index: usize) {
        let [w, h] = self.dimensions(e.pair("size").unwrap_or([0.2, 0.05]));
        let count = e.uint("itemsPerLine").unwrap_or(5).clamp(1, 32);
        let lines = e.uint("lines").unwrap_or(1).clamp(1, 32);
        let side = (w / count as f32).min(h / lines as f32);
        let area = self.place(e, [w, h], [0.; 2]);
        let metadata = page.metadata(index);
        let value = |field| metadata?.get(field).filter(|s| !s.is_empty());
        let slots = e.string("slots").unwrap_or("all").to_ascii_lowercase();
        let mut order = Vec::new();
        const ALL: [&str; 9] = [
            "collection",
            "folder",
            "favorite",
            "completed",
            "kidgame",
            "broken",
            "controller",
            "altemulator",
            "manual",
        ];
        for slot in slots.split(|c: char| c == ',' || c.is_whitespace()) {
            if ALL.contains(&slot) && !order.contains(&slot) {
                order.push(slot);
            }
        }
        if slots
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|s| s == "all")
        {
            for slot in ALL {
                if !order.contains(&slot) {
                    order.push(slot);
                }
            }
        }
        let mut shown = 0;
        for slot in order {
            let show = match slot {
                "folder" => page.folder(index),
                "favorite" => page.favorite(index) == Some(true),
                // GamelistView::updateView shows membership only while editing a list.
                "collection" => false,
                "controller" | "altemulator" => value(slot).is_some(),
                "manual" => self.manual(page, index) == Some(true),
                _ => metadata.is_some_and(|m| m.flag(slot)),
            };
            if !show {
                continue;
            }
            let bounds = Rect {
                x: area.x + (shown % count) as f32 * side,
                y: area.y + (shown / count) as f32 * side,
                width: side,
                height: side,
            };
            let (icon, fallback) = match slot {
                "controller" => (
                    value(slot).and_then(|name| e.path(&format!("controller_{name}"))),
                    "C",
                ),
                "folder" if value("folderlink").is_some() => (e.path("customFolderLinkIcon"), "↗"),
                "favorite" => (None, "★"),
                "completed" => (None, "✓"),
                "broken" => (None, "!"),
                "kidgame" => (None, "K"),
                "manual" => (None, "M"),
                "altemulator" => (None, "E"),
                _ => (None, "+"),
            };
            self.symbol(
                icon.or_else(|| e.path(&format!("badge_{slot}"))),
                bounds,
                alpha(
                    e.color("badgeIconColor").unwrap_or(u32::MAX),
                    e.float("opacity").unwrap_or(1.),
                ),
                fallback,
            );
            shown += 1;
            if shown == count * lines {
                break;
            }
        }
    }
}

// SystemView::updateGameCount, ES-DE 0b2897d. Recent and Favorites
// don't repeat the favorite count beside their game count.
fn game_count(key: &Key, counts: retroflux_browser::Counts, field: &str) -> Option<String> {
    let single = key.collection == retroflux_theme::Collection::Auto
        && matches!(key.id.as_str(), "favorites" | "recent");
    let games = quantity(counts.games, "game");
    let favorites = quantity(counts.favorites, "favorite");
    Some(match field {
        "gamecount" if !single => format!("{games} ({favorites})"),
        "gamecount" | "gamecountGames" => games,
        "gamecountGamesNoText" => counts.games.to_string(),
        "gamecountFavorites" if !single => favorites,
        "gamecountFavoritesNoText" if !single => counts.favorites.to_string(),
        _ => return None,
    })
}

fn quantity(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn datetime(e: &Element, field: &str, raw: Option<&str>) -> String {
    use std::fmt::Write;
    let relative = e
        .boolean("displayRelative")
        .unwrap_or(field == "lastplayed");
    let Some(date) = raw
        .filter(|s| *s != "19700101T000000")
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S").ok())
    else {
        return e
            .string("defaultValue")
            .unwrap_or(if relative { "never" } else { "unknown" })
            .into();
    };
    if relative {
        let age = chrono::Local::now()
            .naive_local()
            .signed_duration_since(date);
        for (n, unit) in [
            (age.num_days(), "day"),
            (age.num_hours(), "hour"),
            (age.num_minutes(), "minute"),
            (age.num_seconds().max(0), "second"),
        ] {
            if n > 0 || unit == "second" {
                return format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
            }
        }
    }
    // An unsupported theme format must not panic via Display::to_string.
    let mut result = String::new();
    if write!(
        result,
        "{}",
        date.format(e.string("format").unwrap_or("%Y-%m-%d"))
    )
    .is_err()
    {
        return date.date().to_string();
    }
    result
}
