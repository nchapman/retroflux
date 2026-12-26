use super::{BAYER, Pixel, Quad, Range, Surface, paint_span, rounded_coverage};

// The channels blend independently. Pack each result into its final bit
// position so a repeated translucent fill costs three lookups and two ORs.
struct BlendTable {
    red: [u16; 32],
    green: [u16; 64],
    blue: [u16; 32],
}

impl BlendTable {
    fn new(color: [u8; 4]) -> Self {
        Self {
            red: std::array::from_fn(|i| ((i as u16) << 11).blend(color) & 0xf800),
            green: std::array::from_fn(|i| ((i as u16) << 5).blend(color) & 0x07e0),
            blue: std::array::from_fn(|i| (i as u16).blend(color) & 0x001f),
        }
    }

    fn apply(&self, pixel: u16) -> u16 {
        let p = usize::from(pixel);
        self.red[p >> 11] | self.green[(p >> 5) & 63] | self.blue[p & 31]
    }
}

pub(super) fn solid(
    surface: &mut Surface<'_, u16>,
    quad: &Quad,
    radius: f32,
    x: Range<usize>,
    rows: Range<usize>,
) {
    let [x0, y0, x1, y1] = quad.visible;
    let [left, top, width, height] = quad.bounds;
    let table = (quad.color[3] != 255).then(|| BlendTable::new(quad.color));
    let opaque = 0u16.blend(quad.color);
    surface.spans(x, rows, |y, span, row| {
        let paint = |start, row: &mut [u16]| paint_span(quad, radius, &[], 0, y, start, row);
        let dy = y as f32 + 0.5 - top;
        // Between the corner arcs the whole width is available. On corner
        // rows only the strip between the two arc centers is guaranteed flat.
        let inset = if dy.min(height - dy) < radius {
            radius
        } else {
            0.
        };
        let a = span.start.max(x0.max(left + inset).ceil() as usize);
        let b = span.end.min(x1.min(left + width - inset).floor() as usize);
        // Check both ends with the original distance math: fractional box
        // edges can round differently when measured from the opposite side.
        let covered =
            |x: usize| rounded_coverage(x as f32 + 0.5 - left, dy, width, height, radius) >= 1.;
        if a >= b
            || (y as f32) < y0
            || y as f32 + 1. > y1
            || (radius > 0. && (!covered(a) || !covered(b - 1)))
        {
            return paint(span.start, row);
        }
        let (lo, rest) = row.split_at_mut(a - span.start);
        let (middle, hi) = rest.split_at_mut(b - a);
        paint(span.start, lo);
        if let Some(table) = &table {
            for pixel in middle {
                *pixel = table.apply(*pixel);
            }
        } else {
            middle.fill(opaque);
        }
        paint(b, hi);
    });
}

pub(super) fn gradient<'a>(
    surface: &mut Surface<'_, u16>,
    x: Range<usize>,
    rows: Range<usize>,
    src: &[[u8; 4]],
    columns: &[u16],
    input_row: impl Fn(usize) -> &'a [[u8; 4]],
) -> bool {
    if src.iter().all(|p| p[3] == 255) {
        shade_rows(
            surface,
            x,
            rows,
            columns,
            input_row,
            |[r, g, b, _]| [u16::from(r) * 31, u16::from(g) * 63, u16::from(b) * 31],
            |_, [r, g, b], bias| {
                ((r + bias) / 255) << 11 | ((g + 255 - bias) / 255) << 5 | ((b + bias) / 255)
            },
        );
    } else if src.iter().all(|p| p[..3] == [0; 3]) {
        // Cancel the common factor of 255 in blend_biased. Its inverted
        // green rounding term is (255*255 - 1 - bias*255) / 255 = 254 - bias.
        shade_rows(
            surface,
            x,
            rows,
            columns,
            input_row,
            |p| 255 - u16::from(p[3]),
            |old, keep, bias| {
                let red = ((old >> 11) * keep + bias) / 255;
                let green = (((old >> 5) & 63) * keep + (254 - bias)) / 255;
                let blue = ((old & 31) * keep + bias) / 255;
                red << 11 | green << 5 | blue
            },
        );
    } else {
        return false;
    }
    true
}

fn shade_rows<'a, T: Copy + Default>(
    surface: &mut Surface<'_, u16>,
    x: Range<usize>,
    rows: Range<usize>,
    columns: &[u16],
    input_row: impl Fn(usize) -> &'a [[u8; 4]],
    prepare: impl Fn([u8; 4]) -> T,
    shade: impl Fn(u16, T, u16) -> u16,
) {
    let start = x.start;
    let mut scratch = vec![T::default(); columns.len()];
    let mut previous = None;
    surface.spans(x, rows, |y, span, dst| {
        // Stretch each source row once, even when an aperture splits it.
        let input = input_row(y);
        if previous != Some(input.as_ptr()) {
            previous = Some(input.as_ptr());
            for (out, &column) in scratch.iter_mut().zip(columns) {
                *out = prepare(input[usize::from(column)]);
            }
        }
        let bias: [u16; 4] = std::array::from_fn(|i| BAYER[y % 4][(span.start + i) % 4] * 16 + 8);
        let samples = &scratch[span.start - start..span.end - start];
        let (blocks, tail) = dst.as_chunks_mut::<8>();
        let (inputs, rest) = samples.as_chunks::<8>();
        for (block, input) in blocks.iter_mut().zip(inputs) {
            for i in 0..8 {
                block[i] = shade(block[i], input[i], bias[i % 4]);
            }
        }
        for (i, (pixel, &sample)) in tail.iter_mut().zip(rest).enumerate() {
            *pixel = shade(*pixel, sample, bias[i % 4]);
        }
    });
}
