use super::*;
use retroflux_video::{Rotation, SoftwareImage, Viewport};

#[test]
#[ignore = "requires a GLES window; run handheld:test"]
fn analytic_stripes() {
    stripes(false);
}

#[test]
#[ignore = "requires a GLES 3 window; run handheld:test"]
fn cached_stripes() {
    stripes(true);
}

#[test]
#[ignore = "requires a GLES window; run handheld:test"]
fn missing_fragment_highp_uses_nearest() {
    let mut screen = Screen::with_size(Device::Brick, false, (640, 480)).unwrap();
    let gl = screen.context();
    // Simulate the missing capability without undefining a reserved GL macro.
    let fragment = include_str!("coverage.frag")
        .replace("GL_FRAGMENT_PRECISION_HIGH", "TEST_FRAGMENT_PRECISION_HIGH");
    let mut blitter = Blitter::with_coverage_shader(gl.clone(), &fragment).unwrap();
    let pixels = [[0, 0, 0, 255], [255; 4], [0, 0, 0, 255]];
    screen
        .frame
        .upload((3, 1), SoftwareImage::Rgba(&pixels))
        .unwrap();
    let rect = Viewport {
        x: 0,
        y: 0,
        width: 8,
        height: 480,
    };
    blitter
        .draw(
            screen.frame.id,
            (3, 1),
            480,
            rect,
            (Rotation::default(), false),
        )
        .unwrap();
    let mut row = [[0; 4]; 8];
    read(&gl, (8, 1), &mut row);
    // Coverage would give the two outer edges of the white band 1/3 intensity.
    assert_eq!(row.map(|p| p[0]), [0, 0, 0, 255, 255, 0, 0, 0]);
}

fn read(gl: &glow::Context, (w, h): (u32, u32), image: &mut [[u8; 4]]) {
    assert_eq!(image.len(), (w * h) as usize);
    // SAFETY: Read the current backbuffer into complete RGBA8 rows.
    unsafe {
        gl.read_pixels(
            0,
            0,
            w as i32,
            h as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(image.as_flattened_mut())),
        );
    }
    check_gl(gl, "reading scaled stripes").unwrap();
}

// Integer reference: an enlarged pixel spans at most two source cells.
// On a reduced axis GL_LINEAR instead interpolates between texel centers.
#[derive(Clone, Copy)]
struct Taps {
    first: usize,
    second: usize,
    left: u32,
    right: u32,
}

fn axis(source: u32, extent: u32) -> Vec<Taps> {
    (0..extent)
        .map(|i| {
            let (first, right, total) = if extent >= source {
                let start = i * source;
                let first = start / extent;
                let end = start + source;
                (first, end.saturating_sub((first + 1) * extent), source)
            } else {
                // (i + 1/2) * source / extent - 1/2, in texel-center units.
                let center = (2 * i + 1) * source - extent;
                let total = 2 * extent;
                (center / total, center % total, total)
            };
            Taps {
                first: first as usize,
                second: (first + u32::from(right != 0)) as usize,
                left: total - right,
                right,
            }
        })
        .collect()
}

fn sample(frame: &[[u8; 4]], width: usize, x: Taps, y: Taps) -> [u8; 3] {
    let a = frame[y.first * width + x.first];
    if x.right == 0 && y.right == 0 {
        return [a[0], a[1], a[2]];
    }
    let b = frame[y.first * width + x.second];
    let c = frame[y.second * width + x.first];
    let d = frame[y.second * width + x.second];
    let total = (x.left + x.right) * (y.left + y.right);
    let channel = |i: usize| {
        let top = a[i] as u32 * x.left + b[i] as u32 * x.right;
        let bottom = c[i] as u32 * x.left + d[i] as u32 * x.right;
        ((top * y.left + bottom * y.right + total / 2) / total) as u8
    };
    [channel(0), channel(1), channel(2)]
}

#[test]
fn reference_blends_coverage_and_linear_centers() {
    let frame = [[0; 4], [255; 4], [0; 4]];
    let row = |extent| {
        let y = axis(1, 1)[0];
        axis(3, extent)
            .into_iter()
            .map(|x| sample(&frame, 3, x, y)[0])
            .collect::<Vec<_>>()
    };
    assert_eq!(row(8), [0, 0, 85, 255, 255, 85, 0, 0]);
    assert_eq!(row(2), [64, 64]);
}

struct Fixture {
    screen: Screen,
    output: (u32, u32),
    image: Vec<[u8; 4]>,
    frame: Vec<[u8; 4]>,
}

impl Fixture {
    fn upload(&mut self, (w, h): (u32, u32), phase: u32, period: u32) {
        self.frame.clear();
        self.frame.extend((0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            [
                u8::from((x + phase) % period == 1) * 255,
                ((y + phase) % 2 * 255) as u8,
                (x * 29 + y * 73 + phase * 11) as u8,
                255,
            ]
        }));
        self.screen
            .frame
            .upload((w, h), SoftwareImage::Rgba(&self.frame))
            .unwrap();
    }

    fn check(&mut self, rect: Viewport, rotation: Rotation, bottom_left: bool) -> bool {
        let screen = &mut self.screen;
        let source = screen.frame.size();
        let (ow, oh) = self.output;
        screen.begin();
        screen
            .blitter
            .draw(screen.frame.id, source, oh, rect, (rotation, bottom_left))
            .unwrap();
        read(&screen.gl, self.output, &mut self.image);

        let (w, h) = rotation.size((rect.width, rect.height));
        let exact = w.is_multiple_of(source.0) && h.is_multiple_of(source.1);
        // Allow two code values for hardware interpolation and rounding only.
        let tolerance = if exact { 0 } else { 2 };
        let horizontal = axis(source.0, w);
        let vertical = axis(source.1, h);
        for (j, row) in self.image.chunks_exact(ow as usize).rev().enumerate() {
            let y = (j as i32 - rect.y) as u32;
            for (i, pixel) in row.iter().enumerate() {
                let x = (i as i32 - rect.x) as u32;
                if x >= rect.width || y >= rect.height {
                    assert_eq!(&pixel[..3], [0; 3], "outside {rect:?} at ({i},{j})");
                    continue;
                }
                let (u, v) = match rotation.turns() {
                    1 => (w - 1 - y, x),
                    2 => (w - 1 - x, h - 1 - y),
                    3 => (y, h - 1 - x),
                    _ => (x, y),
                };
                let v = if bottom_left { h - 1 - v } else { v };
                let expected = sample(
                    &self.frame,
                    source.0 as usize,
                    horizontal[u as usize],
                    vertical[v as usize],
                );
                assert!(
                    pixel[0].abs_diff(expected[0]) <= tolerance
                        && pixel[1].abs_diff(expected[1]) <= tolerance
                        && pixel[2].abs_diff(expected[2]) <= tolerance,
                    "{source:?} to {ow}x{oh} {rect:?} {rotation:?} bottom_left={bottom_left} at ({i},{j}): {pixel:?} vs {expected:?}"
                );
            }
        }
        exact
    }
}

fn stripes(cached: bool) {
    let (mut enlarged, mut exact, mut reduced) = (0, 0, 0);
    for output in [(640, 480), (752, 560), (1024, 768), (1280, 720), (853, 641)] {
        let screen = Screen::with_size(Device::Brick, false, output).unwrap();
        assert_eq!(
            screen.gl.version().major >= 3,
            cached,
            "unexpected GLES version"
        );
        let mut fixture = Fixture {
            screen,
            output,
            image: vec![[0; 4]; (output.0 * output.1) as usize],
            frame: Vec::new(),
        };
        // Across five displays, six inputs, four turns and two scale modes,
        // exercise both upload reuse and a new source on the same blitter.
        for (width, height, aspect) in [
            (256, 224, 4. / 3.),
            (240, 160, 1.5),
            (160, 144, 160. / 144.),
            (320, 240, 4. / 3.),
            (512, 224, 4. / 3.),
            (257, 223, 1.2),
        ] {
            let source = (width, height);
            fixture.upload(source, 0, 2);
            let geometry = Geometry {
                width,
                height,
                aspect_ratio: Some(aspect),
            };
            for turns in 0..4 {
                let rotation = Rotation::new(turns);
                let fit = |scale| rotation.fit(output, source, geometry, scale).unwrap();
                let core = fit(Scale::Fit);
                let cropped = fit(Scale::CroppedBase);
                let base = fit(Scale::FitBase);
                // Include fractional base-aspect draws even when Cropped now
                // accepts a whole-number enlargement after a quarter turn.
                if base != core && base != cropped {
                    fixture.check(base, rotation, false);
                }
                for rect in [core, cropped] {
                    let (w, h) = rotation.size((rect.width, rect.height));
                    let integer = fixture.check(rect, rotation, false);
                    if w < width || h < height {
                        reduced += 1;
                    } else {
                        enlarged += 1;
                        exact += usize::from(integer);
                    }
                }
            }
        }
        if output == (640, 480) {
            retained_stripes(&mut fixture);
        }
    }
    assert_eq!((enlarged, exact, reduced), (236, 130, 4));
}

fn retained_stripes(fixture: &mut Fixture) {
    fixture.upload((240, 160), 0, 3);
    // Switch between repeated tiles, independent axes, nearest and linear
    // on one upload, including both directions of mixed scaling.
    for extent in [
        (640, 480),
        (640, 427),
        (641, 481),
        (480, 320),
        (120, 80),
        (173, 311),
        (401, 113),
        (157, 103),
        (640, 480),
    ] {
        for turns in 0..4 {
            let rotation = Rotation::new(turns);
            let (width, height) = rotation.size(extent);
            let rect = Viewport {
                x: (640 - width as i32) / 2,
                y: (480 - height as i32) / 2,
                width,
                height,
            };
            for bottom_left in [false, true] {
                fixture.check(rect, rotation, bottom_left);
            }
        }
    }
    // Invalidate the map on source size alone, then scroll without resizing.
    let rect = Viewport {
        x: 0,
        y: 0,
        width: 640,
        height: 480,
    };
    for source in [(240, 160), (257, 223), (240, 160)] {
        for phase in 0..3 {
            fixture.upload(source, phase, 3);
            fixture.check(rect, Rotation::default(), false);
        }
        fixture.check(rect, Rotation::default(), true);
    }
}
