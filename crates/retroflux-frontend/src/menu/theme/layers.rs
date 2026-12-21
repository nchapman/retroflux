use std::borrow::Cow;
use std::path::Path;

use retroflux_theme::Element;
use retroflux_ui::{Rect, TextAlign, TextStyle};

use super::assets::{Bitmap, Raster};
use super::data::{Key, Page, media_path};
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

    pub(super) fn layer(&mut self, e: &Element, page: &Page<'_>, index: usize, key: &Key) {
        if e.boolean("metadataElement") == Some(true) && page.folder(index) && !key.systems {
            return;
        }
        match e.kind.as_str() {
            "image" | "video" => self.image_layer(e, page, index),
            "datetime" | "text" | "gamelistinfo" => {
                let text = if e.kind == "gamelistinfo" {
                    Some(format!("{} / {}", index + 1, page.len()).into())
                } else if let Some(field) = e.string("systemdata") {
                    match field {
                        "name" => Some(key.id.as_str().into()),
                        "fullname" => Some(key.name.as_str().into()),
                        _ => None,
                    }
                } else if let Some(field) = e.string("metadata") {
                    if key.systems {
                        None
                    } else {
                        page.binding(key, index, field)
                    }
                } else {
                    e.string("text").map(Cow::Borrowed)
                };
                if let Some(value) = text.or_else(|| e.string("defaultValue").map(Cow::Borrowed)) {
                    self.label(e, &letter_case(value, e));
                }
            }
            "rating" if !page.folder(index) => self.stars(e),
            "badges" => self.badges(e, page, index),
            _ => (),
        }
    }

    fn label(&mut self, e: &Element, value: &str) {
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
        if w == 0. {
            w = self.canvas.text_width(value, style).ceil();
        }
        if h == 0. {
            h = line;
        }
        if e.string("containerType") != Some("horizontal") {
            style.lines = ((h / line).floor() as usize).clamp(1, 64);
        }
        let mut bounds = self.place(e, [w, h], [0.; 2]);
        if let Some(bg) = e.color("backgroundColor") {
            self.canvas.fill(bounds, color(alpha(bg, opacity)), 0.);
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
        self.canvas.text(bounds, value, style);
    }

    pub(super) fn media(
        &mut self,
        e: &Element,
        game: Option<&retroflux_browser::Game>,
        raster: Raster,
    ) -> Option<Bitmap> {
        let game = game?;
        e.string("imageType")?
            .split(|c: char| c == ',' || c.is_whitespace())
            .find_map(|kind| {
                let path = media_path(&game.path, kind)?;
                self.assets.request(&path, raster, true)
            })
    }

    fn image_layer(&mut self, e: &Element, page: &Page<'_>, index: usize) {
        let (size, fit) = if let Some(s) = e.pair("imageSize").or_else(|| e.pair("size")) {
            (s, Fit::Exact)
        } else if let Some(s) = e.pair("imageCropSize").or_else(|| e.pair("cropSize")) {
            (
                s,
                Fit::Cover(
                    e.pair("imageCropPos")
                        .or_else(|| e.pair("cropPos"))
                        .unwrap_or([0.5; 2]),
                ),
            )
        } else {
            (
                e.pair("imageMaxSize")
                    .or_else(|| e.pair("maxSize"))
                    .unwrap_or_default(),
                Fit::Contain,
            )
        };
        let size = self.dimensions(size);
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
        let image = self.media(e, page.game(index), raster).or_else(|| {
            let keys = if e.kind == "video" {
                &["defaultImage"][..]
            } else {
                &["path", "default"][..]
            };
            keys.iter()
                .find_map(|k| self.assets.request(e.path(k)?, raster, false))
        });
        let Some(b) = image else {
            return;
        };
        let dimensions = fit.size(size, &b, self.scale);
        let mut bounds = self.place(e, dimensions, [0.; 2]);
        if let Fit::Cover(pos) = fit {
            let clip = self.place(e, size, [0.; 2]);
            bounds.x = clip.x + (clip.width - bounds.width) * pos[0].clamp(0., 1.);
            bounds.y = clip.y + (clip.height - bounds.height) * pos[1].clamp(0., 1.);
            self.canvas.set_clip(Some(clip));
        }
        if let Ok(rgba) = b.pixels.as_ref().try_into() {
            self.canvas.fill(
                bounds,
                retroflux_ui::Color(rgba),
                e.float("cornerRadius").unwrap_or(0.) * self.width,
            );
        } else {
            self.canvas.image(bounds, b.width, b.height, b.pixels);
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

    fn stars(&mut self, e: &Element) {
        let [w, h] = self.dimensions(e.pair("size").unwrap_or([0., 0.05]));
        let side = if h > 0. { h } else { w / 5. };
        let mut bounds = self.place(e, [side * 5., side], [0.; 2]);
        bounds.width = side;
        // No library rating yet: render the theme's unrated state.
        for _ in 0..5 {
            self.icon(
                e.path("unfilledPath"),
                bounds,
                e.color("color").unwrap_or(u32::MAX),
            );
            bounds.x += side;
        }
    }

    fn badges(&mut self, e: &Element, page: &Page<'_>, index: usize) {
        let [w, h] = self.dimensions(e.pair("size").unwrap_or([0.2, 0.05]));
        let count = e.uint("itemsPerLine").unwrap_or(5).clamp(1, 32);
        let side = (w / count as f32).min(h);
        let mut bounds = self.place(e, [w, h], [0.; 2]);
        bounds.width = side;
        bounds.height = side;
        for slot in e
            .string("slots")
            .unwrap_or("folder,favorite")
            .split(',')
            .map(str::trim)
        {
            let show = match slot {
                "folder" => page.folder(index),
                "favorite" => page.favorite(index) == Some(true),
                "collection" => {
                    matches!(page,Page::Library(b,_) if matches!(b.location(), retroflux_browser::Location::Playlist(_)))
                }
                _ => false,
            };
            if show
                && self.icon(
                    e.path(&format!("badge_{slot}")),
                    bounds,
                    e.color("badgeIconColor").unwrap_or(u32::MAX),
                )
            {
                bounds.x += side;
            }
        }
    }
}
