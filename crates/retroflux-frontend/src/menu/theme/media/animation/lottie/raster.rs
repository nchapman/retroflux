use std::time::{Duration, Instant};

use peniko::kurbo::{Affine, Cap, Join, PathEl, Point, Shape};
use peniko::{Brush, Compose, GradientKind};
use resvg::tiny_skia as sk;
use velato::RenderSink;
use velato::model::{ImageAsset, fixed};

struct Layer {
    parent: sk::Pixmap,
    paint: sk::PixmapPaint,
    mask: Option<sk::Mask>,
}

pub(super) struct Sink {
    canvas: sk::Pixmap,
    stack: Vec<Layer>,
    root: bool,
    deadline: Instant,
    segments: usize,
    failed: bool,
}

impl Sink {
    pub(super) fn new(w: u32, h: u32) -> Option<Self> {
        Some(Self {
            canvas: sk::Pixmap::new(w, h)?,
            stack: Vec::new(),
            root: false,
            deadline: Instant::now() + Duration::from_millis(150),
            segments: 16384,
            failed: false,
        })
    }

    pub(super) fn finish(self) -> Option<sk::Pixmap> {
        (!self.failed && self.stack.is_empty() && Instant::now() <= self.deadline)
            .then_some(self.canvas)
    }

    fn push(&mut self, paint: sk::PixmapPaint, mask: Option<sk::Mask>) {
        if self.failed || self.stack.len() >= 6 || Instant::now() > self.deadline {
            self.failed = true;
            return;
        }
        let Some(surface) = sk::Pixmap::new(self.canvas.width(), self.canvas.height()) else {
            self.failed = true;
            return;
        };
        let parent = std::mem::replace(&mut self.canvas, surface);
        self.stack.push(Layer {
            parent,
            paint,
            mask,
        });
    }

    fn path(&mut self, shape: &impl Shape, matrix: Affine) -> Option<(sk::Path, sk::Transform)> {
        if self.failed || Instant::now() > self.deadline {
            self.failed = true;
            return None;
        }
        let [a, b, c, d, x, y] = matrix.as_coeffs().map(|v| v as f32);
        let transform = sk::Transform::from_row(a, b, c, d, x, y);
        let mut builder = sk::PathBuilder::new();
        for item in shape.path_elements(0.1) {
            if self.segments == 0 || !item.is_finite() {
                self.failed = true;
                return None;
            }
            self.segments -= 1;
            match item {
                PathEl::MoveTo(p) => builder.move_to(p.x as f32, p.y as f32),
                PathEl::LineTo(p) => builder.line_to(p.x as f32, p.y as f32),
                PathEl::QuadTo(p, q) => {
                    builder.quad_to(p.x as f32, p.y as f32, q.x as f32, q.y as f32)
                }
                PathEl::CurveTo(p, q, r) => builder.cubic_to(
                    p.x as f32, p.y as f32, q.x as f32, q.y as f32, r.x as f32, r.y as f32,
                ),
                PathEl::ClosePath => builder.close(),
            }
        }
        let path = builder.finish()?;
        let bounds = path.bounds().transform(transform)?;
        if bounds.width().max(bounds.height()) > 32768. {
            return None;
        }
        Some((path, transform))
    }
}

impl RenderSink for Sink {
    fn push_layer(
        &mut self,
        blend: impl Into<peniko::BlendMode>,
        alpha: f32,
        _: Affine,
        _: &impl Shape,
    ) {
        // Velato uses full-canvas layers for opacity groups and track mattes.
        let blend_mode = match blend.into().compose {
            Compose::SrcIn => sk::BlendMode::SourceIn,
            Compose::SrcOut => sk::BlendMode::SourceOut,
            _ => sk::BlendMode::SourceOver,
        };
        self.push(
            sk::PixmapPaint {
                opacity: alpha.clamp(0., 1.),
                blend_mode,
                ..Default::default()
            },
            None,
        );
    }

    fn push_clip_layer(&mut self, transform: Affine, shape: &impl Shape) {
        // The outer clip is exactly the destination rectangle.
        if !self.root {
            self.root = true;
            return;
        }
        if self.failed {
            return;
        }
        let Some(mut mask) = sk::Mask::new(self.canvas.width(), self.canvas.height()) else {
            self.failed = true;
            return;
        };
        if let Some((path, transform)) = self.path(shape, transform) {
            mask.fill_path(&path, sk::FillRule::Winding, true, transform);
        }
        self.push(sk::PixmapPaint::default(), Some(mask));
    }

    fn pop_layer(&mut self) {
        if self.failed {
            return;
        }
        if let Some(mut layer) = self.stack.pop() {
            layer.parent.draw_pixmap(
                0,
                0,
                self.canvas.as_ref(),
                &layer.paint,
                sk::Transform::identity(),
                layer.mask.as_ref(),
            );
            self.canvas = layer.parent;
        }
    }

    fn draw(
        &mut self,
        stroke: Option<&fixed::Stroke>,
        transform: Affine,
        brush: &fixed::Brush,
        shape: &impl Shape,
    ) {
        let Some((path, transform)) = self.path(shape, transform) else {
            return;
        };
        let Some(shader) = shader(brush) else {
            self.failed = true;
            return;
        };
        let paint = sk::Paint {
            shader,
            anti_alias: true,
            ..Default::default()
        };
        if let Some(stroke) = stroke {
            let style = sk::Stroke {
                width: stroke.width as f32,
                miter_limit: stroke.miter_limit.clamp(1., 32.) as f32,
                line_cap: match stroke.start_cap {
                    Cap::Butt => sk::LineCap::Butt,
                    Cap::Round => sk::LineCap::Round,
                    Cap::Square => sk::LineCap::Square,
                },
                line_join: match stroke.join {
                    Join::Bevel => sk::LineJoin::Bevel,
                    Join::Miter => sk::LineJoin::Miter,
                    Join::Round => sk::LineJoin::Round,
                },
                ..Default::default()
            };
            if style.width > 0. && style.width <= 4096. {
                self.canvas
                    .stroke_path(&path, &paint, &style, transform, None);
            }
        } else {
            self.canvas
                .fill_path(&path, &paint, sk::FillRule::Winding, transform, None);
        }
    }

    fn draw_image(&mut self, _: &ImageAsset, _: Affine, _: f64) {
        self.failed = true;
    }
}

#[test]
fn unsupported_brush_rejects_the_frame_instead_of_omitting_a_shape() {
    let mut sink = Sink::new(16, 16).unwrap();
    let rect = peniko::kurbo::Rect::new(0., 0., 10., 10.);
    let brush = Brush::Gradient(peniko::Gradient::new_sweep((5., 5.), 0., 1.));
    sink.draw(None, Affine::IDENTITY, &brush, &rect);
    assert!(sink.finish().is_none());
}

fn shader(brush: &Brush) -> Option<sk::Shader<'static>> {
    let color = |c: peniko::Color| {
        let c = c.to_rgba8();
        sk::Color::from_rgba8(c.r, c.g, c.b, c.a)
    };
    match brush {
        Brush::Solid(c) => Some(sk::Shader::SolidColor(color(*c))),
        Brush::Gradient(g) => {
            let stops = g
                .stops
                .iter()
                .map(|s| sk::GradientStop::new(s.offset, color(s.color.to_alpha_color())))
                .collect();
            let point = |p: Point| sk::Point::from_xy(p.x as f32, p.y as f32);
            let pad = sk::SpreadMode::Pad;
            let identity = sk::Transform::identity();
            match g.kind {
                GradientKind::Linear(line) => sk::LinearGradient::new(
                    point(line.start),
                    point(line.end),
                    stops,
                    pad,
                    identity,
                ),
                GradientKind::Radial(r) => sk::RadialGradient::new(
                    point(r.start_center),
                    r.start_radius,
                    point(r.end_center),
                    r.end_radius,
                    stops,
                    pad,
                    identity,
                ),
                _ => None,
            }
        }
        _ => None,
    }
}
