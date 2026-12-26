//! Stock fractional filtering. The game texture remains at its source size.
use super::{Program, Texture};
use glow::HasContext;
use std::rc::Rc;

type Size = (u32, u32);

pub(super) struct Coverage {
    analytic: Program,
    maps: Option<Maps>,
}

struct Maps {
    tile: Program,
    axes: Program,
    limit: u32,
    texture: Texture,
    data: Vec<[f32; 2]>,
    current: Option<(Size, Size)>,
}

impl Coverage {
    pub(super) fn new(gl: &Rc<glow::Context>, fragment: &str) -> Result<Self, String> {
        // GLES 3 guarantees highp, RG32F nearest sampling and NPOT repeat.
        // On GLES 2 compute the weights in the shader without extensions.
        let maps = if gl.version().major >= 3 {
            Some(Maps {
                tile: Program::link(gl, include_str!("tile.frag"))?,
                axes: Program::link(gl, include_str!("axes.frag"))?,
                // SAFETY: The SDL window context is current during construction.
                limit: unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) } as u32,
                texture: Texture::new(gl.clone())?,
                data: Vec::new(),
                current: None,
            })
        } else {
            None
        };
        Ok(Self {
            analytic: Program::link(gl, fragment)?,
            maps,
        })
    }

    pub(super) fn prepare(&mut self, source: Size, extent: Size) -> Result<&Program, String> {
        if let Some(maps) = &mut self.maps
            && extent.0.max(extent.1) <= maps.limit
        {
            return maps.prepare(source, extent);
        }
        self.analytic.grid([
            source.0 as f32,
            source.1 as f32,
            extent.0 as f32,
            extent.1 as f32,
        ]);
        Ok(&self.analytic)
    }
}

// The weights repeat every extent / gcd(source, extent) display pixels.
fn repeats(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

// Shift the hardware linear sample so the next texel receives exactly the
// fraction of the output pixel that crosses the boundary. Reduced axes use
// the ordinary pixel center, as in the common WGSL shader.
fn coordinate(i: u32, source: u32, extent: u32) -> f32 {
    if source > extent {
        return (i as f32 + 0.5) / extent as f32;
    }
    let start = u64::from(i) * u64::from(source);
    let cell = start / u64::from(extent);
    let overlap = (start + u64::from(source)).saturating_sub((cell + 1) * u64::from(extent));
    (cell as f32 + 0.5 + overlap as f32 / source as f32) / source as f32
}

impl Maps {
    fn prepare(&mut self, source: Size, extent: Size) -> Result<&Program, String> {
        let gl = &self.texture.gl;
        // SAFETY: Unit one is private to this draw. Always restore unit zero
        // before game uploads, UI composition or returning a setup error.
        unsafe {
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture.id));
        }
        let (w, h) = source;
        let (a, b) = extent;
        let (nx, ny) = (repeats(w, a), repeats(h, b));
        let (tw, th) = (a / nx, b / ny);
        // Bound the repeated map to 32 KiB. Unrelated aspect ratios can
        // otherwise turn a small table into a full-size coordinate image.
        let tiled = u64::from(tw) * u64::from(th) <= 4096;
        let program = if tiled { &self.tile } else { &self.axes };
        let changed = self.current != Some((source, extent));
        if changed {
            self.current = None;
            self.data.clear();
            let (width, height, wrap, grid) = if tiled {
                for y in 0..th {
                    let v = coordinate(y, h, b);
                    self.data.extend((0..tw).map(|x| [coordinate(x, w, a), v]));
                }
                let (x, y) = (nx as f32, ny as f32);
                (tw, th, glow::REPEAT, [x, y, x.recip(), y.recip()])
            } else {
                let n = a.max(b);
                self.data.extend((0..n).map(|i| {
                    [
                        coordinate(i.min(a - 1), w, a),
                        coordinate(i.min(b - 1), h, b),
                    ]
                }));
                (
                    n,
                    1,
                    glow::CLAMP_TO_EDGE,
                    [a as f32 / n as f32, b as f32 / n as f32, 0., 0.],
                )
            };
            program.grid(grid);
            // SAFETY: The current program samples unit one. Each RG32F row
            // is tightly packed and a multiple of the default unpack alignment.
            unsafe {
                for axis in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, axis, wrap as i32);
                }
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RG32F as i32,
                    width as i32,
                    height as i32,
                    0,
                    glow::RG,
                    glow::FLOAT,
                    glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&self.data))),
                );
            }
        }
        // SAFETY: Restore the active unit before checking for a failed upload.
        unsafe { gl.active_texture(glow::TEXTURE0) };
        if changed {
            super::super::check_gl(gl, "preparing coverage coordinates")?;
            self.current = Some((source, extent));
        }
        Ok(program)
    }
}
