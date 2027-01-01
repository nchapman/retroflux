use cosmic_text::{
    Align, Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, FontSystem, Metrics, Shaping, Weight,
    Wrap,
};
use taffy::{compute_leaf_layout, prelude::*};

use crate::element::Content;
use crate::{Color, Element, Frame, Primitive, Rect, Viewport};

/// Long-lived font discovery and shaping state. Share one per application.
pub struct Ui {
    pub(crate) fonts: FontSystem,
    pub(crate) canvas_cache: crate::canvas::Cache,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            fonts: FontSystem::new(),
            canvas_cache: Default::default(),
        }
    }
}

impl Ui {
    /// Prefer a bundled typeface, retaining system fonts for fallback.
    pub fn with_font(family: &str, bytes: Vec<u8>) -> Self {
        let mut ui = Self::default();
        ui.fonts.db_mut().load_font_data(bytes);
        ui.fonts.db_mut().set_sans_serif_family(family);
        ui
    }

    /// Natural width of one line in logical units, before padding or ellipsis.
    pub fn text_width(&mut self, text: &str, size: f32, bold: bool) -> f32 {
        assert!(
            size.is_finite() && size > 0.0,
            "expected a positive font size"
        );
        shape(&mut self.fonts, text, size, 1, bold, false)
            .layout_runs()
            .next()
            .map_or(0.0, |run| run.line_w)
    }

    /// Fill the viewport with `root` and prepare activation targets and paint data.
    pub fn layout<M>(&mut self, viewport: Viewport, root: Element<'_, M>) -> Frame<M> {
        let mut frame = Frame {
            viewport,
            paint: vec![],
            aperture: 0.,
            targets: vec![],
            focus: None,
        };
        let (width, height) = viewport.logical_size();
        let area = Rect {
            width,
            height,
            ..Rect::default()
        };
        let mut layout = Layout {
            fonts: &mut self.fonts,
            frame: &mut frame,
        };
        layout.subtree(root, area, viewport.pixels(area), Color::WHITE, false);
        frame
    }
}

fn shape(
    fonts: &mut FontSystem,
    text: &str,
    size: f32,
    lines: usize,
    bold: bool,
    centered: bool,
) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::new(size, size * 1.25));
    let weight = if bold { Weight::BOLD } else { Weight::NORMAL };
    buffer.set_wrap(if lines == 1 {
        Wrap::None
    } else {
        Wrap::WordOrGlyph
    });
    buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(lines)));
    buffer.set_text(
        text.lines().next().unwrap_or_default(),
        &Attrs::new().weight(weight),
        Shaping::Advanced,
        centered.then_some(Align::Center),
    );
    buffer.shape_until_scroll(fonts, false);
    buffer
}

struct Layout<'a, M> {
    fonts: &'a mut FontSystem,
    frame: &'a mut Frame<M>,
}

impl<M> Layout<'_, M> {
    // A list participates in its parent's layout as one box. Only once we
    // know its actual height do we lay out each visible row in its own box.
    fn subtree(
        &mut self,
        mut root: Element<'_, M>,
        area: Rect,
        clip: Rect,
        color: Color,
        bold: bool,
    ) {
        let mut tree = TaffyTree::new();
        tree.disable_rounding();
        root.style.size = Size {
            width: length(area.width),
            height: length(area.height),
        };
        let id = self.build(&mut tree, &root, bold);
        tree.compute_layout_with_measure(id, Size::MAX_CONTENT, |input, _, buffer, style| {
            compute_leaf_layout(
                input,
                style,
                |_, _| 0.0,
                |_, _| {
                    buffer
                        .as_ref()
                        .and_then(|b| b.layout_runs().next())
                        .map_or(Size::ZERO, |run| Size {
                            width: run.line_w,
                            height: run.line_height,
                        })
                },
            )
        })
        .expect("valid UI tree");
        self.paint(&mut tree, id, root, area, clip, (color, bold));
    }

    fn build(&mut self, tree: &mut TaffyTree<Buffer>, node: &Element<'_, M>, bold: bool) -> NodeId {
        let style = node.style.clone();
        let bold = bold || node.bold;
        match &node.content {
            Content::Group(children) => {
                let ids = children
                    .iter()
                    .map(|child| self.build(tree, child, bold))
                    .collect::<Vec<_>>();
                tree.new_with_children(style, &ids)
            }
            Content::List(_) | Content::Image(_) => tree.new_leaf(style),
            Content::Label {
                text,
                size,
                lines,
                centered,
            } => {
                let buffer = shape(self.fonts, text, *size, *lines, bold, *centered);
                tree.new_leaf_with_context(style, buffer)
            }
        }
        .expect("children belong to this UI tree")
    }

    fn paint(
        &mut self,
        tree: &mut TaffyTree<Buffer>,
        id: NodeId,
        element: Element<'_, M>,
        parent: Rect,
        clip: Rect,
        inherited: (Color, bool),
    ) {
        let viewport = self.frame.viewport;
        let layout = *tree.layout(id).expect("laid-out element");
        let area = Rect {
            x: parent.x + layout.location.x,
            y: parent.y + layout.location.y,
            width: layout.size.width,
            height: layout.size.height,
        };
        let bounds = viewport.pixels(area);
        let Some(clip) = clip.intersect(bounds) else {
            return;
        };
        let color = element.color.unwrap_or(inherited.0);
        let bold = element.bold || inherited.1;
        if let Some(color) = element.background {
            let radius =
                (element.radius * viewport.scale).min(bounds.width.min(bounds.height) / 2.0);
            self.frame.paint.push(Primitive::Rect {
                bounds,
                clip,
                color,
                radius,
            });
        }
        if let Some(message) = element.action {
            if element.focused {
                self.frame.focus = Some(self.frame.targets.len());
            }
            self.frame
                .targets
                .push(crate::frame::Target::fixed(clip, message));
        }
        let pad = layout.padding;
        let content = Rect {
            x: area.x + pad.left,
            y: area.y + pad.top,
            width: area.width - pad.left - pad.right,
            height: area.height - pad.top - pad.bottom,
        };
        match element.content {
            Content::Group(children) => {
                for (i, child) in children.into_iter().enumerate() {
                    let child_id = tree.child_at_index(id, i).expect("existing child");
                    self.paint(tree, child_id, child, area, clip, (color, bold));
                }
            }
            Content::Image(image) => {
                let bounds = viewport.pixels(content);
                if let Some(clip) = clip.intersect(bounds) {
                    self.frame.paint.push(Primitive::Image {
                        bounds,
                        clip,
                        image,
                    });
                }
            }
            Content::Label { .. } => {
                let buffer = tree.get_node_context_mut(id).expect("shaped label");
                self.label(buffer, content, clip, color);
            }
            Content::List(mut list) => {
                let Some(clip) = clip.intersect(viewport.pixels(content)) else {
                    return;
                };
                // Never build more rows than there are physical scanlines.
                let height = list.height.max(1.0 / viewport.scale);
                let capacity = (content.height / height).floor() as usize;
                // Keep at least one row on very short surfaces. Reserve both
                // bands together so scrolling never changes the page size.
                let indicators = list.indicators.filter(|markers| {
                    list.count > capacity && content.height >= height + 2.0 * markers.height
                });
                let band = indicators.as_ref().map_or(0.0, |markers| markers.height);
                list.state.fit(
                    list.count,
                    ((content.height - 2.0 * band) / height).floor() as usize,
                );
                let visible = list.state.visible();
                if let Some(markers) = indicators {
                    let above = Rect {
                        height: band,
                        ..content
                    };
                    if visible.start > 0 {
                        self.subtree(markers.above, above, clip, color, bold);
                    }
                    if visible.end < list.count {
                        let below = Rect {
                            y: content.y + band + visible.len() as f32 * height,
                            ..above
                        };
                        self.subtree(markers.below, below, clip, color, bold);
                    }
                }
                for (offset, index) in visible.enumerate() {
                    let selected = list.state.selected() == Some(index);
                    let mut row = (list.build)(index, selected);
                    row.focused = selected && element.focused;
                    let area = Rect {
                        y: content.y + band + offset as f32 * height,
                        height,
                        ..content
                    };
                    self.subtree(row, area, clip, color, bold);
                }
            }
        }
    }

    fn label(&mut self, buffer: &mut Buffer, content: Rect, clip: Rect, color: Color) {
        let viewport = self.frame.viewport;
        let Some(clip) = clip.intersect(viewport.pixels(content)) else {
            return;
        };
        buffer.set_size(Some(content.width), None);
        buffer.shape_until_scroll(self.fonts, false);
        self.frame.label(buffer, content, clip, color, usize::MAX);
    }
}

impl<M> Frame<M> {
    pub(crate) fn label(
        &mut self,
        buffer: &Buffer,
        content: Rect,
        clip: Rect,
        color: Color,
        lines: usize,
    ) {
        let height: f32 = buffer
            .layout_runs()
            .take(lines)
            .map(|run| run.line_height)
            .sum();
        self.label_lines(
            buffer,
            content.x,
            content.y + (content.height - height) / 2.,
            clip,
            color,
            0..lines,
        );
    }

    pub(crate) fn label_lines(
        &mut self,
        buffer: &Buffer,
        x: f32,
        y: f32,
        clip: Rect,
        color: Color,
        lines: std::ops::Range<usize>,
    ) {
        let viewport = self.viewport;
        let mut top = (lines.start == 0).then_some(0.);
        for run in buffer.layout_runs().skip(lines.start).take(lines.len()) {
            // cosmic-text 0.19 can start the last line with the space it wrapped at.
            let wrapped = !run.rtl && run.glyphs.first().is_some_and(|glyph| glyph.start > 0);
            let spaces = run
                .glyphs
                .iter()
                .take_while(|glyph| wrapped && run.text[glyph.start..glyph.end].trim().is_empty())
                .count();
            let (spaces, glyphs) = run.glyphs.split_at(spaces);
            let mut indent: f32 = spaces.iter().map(|glyph| glyph.w).sum();
            if buffer.lines[run.line_i].align() == Some(Align::Center) {
                indent /= 2.0;
            }
            let baseline = y + (run.line_y - *top.get_or_insert(run.line_top));
            let origin = (
                (x - indent) * viewport.scale,
                (baseline * viewport.scale).round(),
            );
            for glyph in glyphs {
                let physical = glyph.physical(origin, viewport.scale);
                self.paint.push(Primitive::Glyph {
                    key: physical.cache_key,
                    x: physical.x,
                    y: physical.y,
                    clip,
                    color,
                });
            }
        }
    }
}
