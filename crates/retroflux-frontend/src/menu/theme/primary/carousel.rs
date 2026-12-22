//! Geometry is evaluated only for the visible band plus its entering edge.
//! See ES-DE 0b2897d CarouselComponent::render and RetroArch 69a4f0e
//! menu/drivers/xmb.c: share a timeline rather than enqueueing per-card work.
use super::{Items, ListState, NavigationMode, Painter, Rect, Scenes, color, scaled};

pub(super) struct Card {
    pub rect: Rect,
    pub focus: f32,
    pub degrees: f32,
    pub raster: [f32; 2],
    pub reflect: bool,
}

impl Card {
    pub fn grid(rect: Rect, active: bool) -> Self {
        Self {
            rect,
            focus: f32::from(active),
            degrees: 0.,
            raster: [rect.width, rect.height],
            reflect: false,
        }
    }
}

impl Painter<'_> {
    pub(super) fn carousel(
        &mut self,
        items: &Items<'_>,
        cursor: &mut ListState,
        scenes: &mut Scenes,
        offset: f32,
    ) -> NavigationMode {
        let Items {
            e,
            bounds,
            page,
            selected,
        } = *items;
        let kind = e.string("type");
        let vertical = matches!(kind, Some("vertical" | "verticalWheel"));
        let wheel = matches!(kind, Some("horizontalWheel" | "verticalWheel"));
        let reflect = !wheel && !vertical && e.boolean("reflections") == Some(true);
        let count = e.float("maxItemCount").unwrap_or(3.).clamp(0.5, 30.);
        let step = if vertical {
            bounds.height
        } else {
            bounds.width
        } / count;
        // A translating strip has one physical pitch. Snapping each card's
        // position separately makes gaps alternate as fractional steps drift.
        let pitch = (step * self.scale).round().max(1.);
        let travel = (offset * pitch).round();
        let step = pitch / self.scale;
        let [w, h] = self.dimensions(
            e.pair("itemSize")
                .unwrap_or([0.25, 0.155])
                .map(|v| v.clamp(0.05, 1.)),
        );
        let zoom = e.float("itemScale").unwrap_or(1.2).clamp(0.2, 3.);
        let [dx, dy] = e.pair("selectedItemOffset").unwrap_or_default();
        let x = bounds.x
            + (bounds.width - w) * 0.5
            + bounds.width * e.float("horizontalOffset").unwrap_or(0.);
        let y = bounds.y
            + (bounds.height - if reflect { 2. * h } else { h }) * 0.5
            + bounds.height * e.float("verticalOffset").unwrap_or(0.);
        let radius = if wheel {
            8
        } else {
            (count * 0.5).ceil() as i32
        };
        let before = e
            .uint("itemsBeforeCenter")
            .map_or(radius, |v| v.min(16) as i32);
        let after = e
            .uint("itemsAfterCenter")
            .map_or(radius, |v| v.min(16) as i32);
        let spacing = e.pair("itemLinearSpacing").unwrap_or_default();
        let scale = e.pair("itemLinearScale").unwrap_or_default();
        let diagonal = e.float("itemDiagonalOffset").unwrap_or(0.).clamp(-1., 1.);
        let angle = e.float("itemRotation").unwrap_or(7.5).clamp(-360., 360.);
        let [ox, oy] = e.pair("itemRotationOrigin").unwrap_or([-3., 0.5]);
        cursor.fit(page.len(), count.ceil() as usize);
        self.canvas
            .fill(bounds, color(e.color("color").unwrap_or(0)), 0.);
        if offset != 0. && bounds.intersect(self.screen()).is_some() {
            self.canvas.focus_only(page.action(selected));
        }
        // Stack in painter's order; hit testing traverses that same order backwards.
        let mut slots = [0i32; 16 + 1 + 16 + 1];
        let start = -before - offset.ceil() as i32;
        let end = after - offset.floor() as i32;
        let slots = &mut slots[..(end - start + 1) as usize];
        for (slot, delta) in slots.iter_mut().zip(start..=end) {
            *slot = delta;
        }
        let stacking = e.string("itemStacking");
        let depth = |delta: i32| {
            let distance = delta as f32 + offset;
            match stacking {
                Some("ascendingRaised" | "descendingRaised") if distance.abs() < 0.5 => 100.,
                Some("ascending" | "ascendingRaised") => distance,
                Some("descending" | "descendingRaised") => -distance,
                _ => -distance.abs(),
            }
        };
        slots.sort_unstable_by(|a, b| depth(*a).total_cmp(&depth(*b)));
        for &delta in slots.iter() {
            let index =
                (selected as isize + delta as isize).rem_euclid(page.len() as isize) as usize;
            let d = delta as f32 + offset;
            let side = usize::from(d > 0.);
            let focus = (1. - d.abs()).max(0.);
            let factor =
                (1. + (zoom - 1.) * focus + d.abs() * scale[side].clamp(-0.5, 1.)).clamp(0.05, 3.);
            let mut rect = Rect {
                x,
                y,
                width: w,
                height: h,
            };
            let degrees = if wheel {
                let rotation = angle * d;
                let (sin, cos) = rotation.to_radians().sin_cos();
                let (rx, ry) = ((0.5 - ox) * w, (0.5 - oy) * h);
                let (a, b) = (rx * (cos - 1.) - ry * sin, rx * sin + ry * (cos - 1.));
                let (a, b) = if vertical { (a, b) } else { (b, -a) };
                rect.x += a;
                rect.y += b;
                if e.boolean("itemAxisHorizontal") == Some(true) {
                    0.
                } else {
                    rotation
                }
            } else {
                let shift = (delta as f32 * pitch + travel) / self.scale
                    * (1. + spacing[side].clamp(-0.5, 1.) * (d.abs() - 1.).max(0.) * 0.5).max(0.1);
                rect.x += if vertical {
                    -diagonal * self.width * d
                } else {
                    shift
                };
                rect.y += if vertical {
                    shift
                } else {
                    -diagonal * self.height * d
                };
                e.float("itemAxisRotation").unwrap_or(0.)
            };
            rect.x += dx * self.width * focus;
            rect.y += dy * self.height * focus;
            let hit = if wheel {
                scaled(rect, factor)
            } else if vertical {
                Rect {
                    y: rect.y + (h - step) * 0.5,
                    height: step,
                    ..bounds
                }
            } else {
                Rect {
                    x: rect.x + (w - step) * 0.5,
                    width: step,
                    ..bounds
                }
            };
            self.tile(
                items,
                index,
                Card {
                    rect: scaled(rect, factor),
                    focus,
                    degrees,
                    reflect,
                    raster: [w, h].map(|v| v * zoom.max(1.)),
                },
                scenes,
            );
            self.canvas.target(hit, page.action(index), delta == 0);
        }
        NavigationMode::Carousel
    }
}
