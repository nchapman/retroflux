//! Workload signatures compare like counters, never time or unlike event units.
use super::{Counters, Serialize};
use std::ops::Range;

// Only name known units. Don't infer a denominator from a shared prefix.
const RATIOS: &[(&str, &str)] = &[
    ("media.hunks_decoded", "media.sectors_read"),
    ("cpu.cache_misses", "cpu.instructions"),
    ("gpu.texture_misses", "gpu.texture_samples"),
    ("ppu.reused_lines", "ppu.lines"),
    ("dma.bytes", "dma.transfers"),
    ("video.sprite_rows", "video.tile_rows"),
];

const MARKERS: &[(&str, &str)] = &[
    ("Media", "media.hunks_decoded"),
    ("Media", "media.sectors_read"),
    ("Rendering", "dist.gpu.primitive.triangles"),
    ("Rendering", "gpu.raster_pixels"),
    ("Rendering", "gpu.texture_samples"),
    ("Rendering", "ppu.indexed_pixels"),
    ("Rendering", "ppu.math_pixels"),
    ("Rendering", "video.sprite_rows"),
    ("Rendering", "video.tile_rows"),
    ("CPU", "cpu.instructions"),
    ("CPU", "m68k.dispatch"),
    ("CPU", "z80.dispatch"),
    ("Transfer", "dma.bytes"),
    ("Transfer", "dma.external_words"),
    ("Transfer", "gpu.upload_pixels"),
    ("Audio", "spu.adpcm_words"),
    ("Audio", "dsp.brr_decodes"),
    ("Audio", "fm.writes"),
];

#[derive(Serialize)]
pub(super) struct Ratio {
    pub denominator: &'static str,
    pub divisor: String,
    pub numerator: &'static str,
    pub total: String,
    pub value: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct Marker {
    pub counter: &'static str,
    pub factor: f64,
    pub group: &'static str,
    pub per_frame: f64,
}

#[derive(Serialize)]
pub(super) struct Workload {
    pub markers: Vec<Marker>,
    pub ratios: Vec<Ratio>,
}

fn sum(v: &[u64]) -> u128 {
    v.iter().copied().map(u128::from).sum()
}

fn ratios(counters: &Counters, range: Range<usize>) -> Vec<Ratio> {
    RATIOS
        .iter()
        .filter_map(|&(numerator, denominator)| {
            let total = sum(&counters.get(numerator)?[range.clone()]);
            let divisor = sum(&counters.get(denominator)?[range.clone()]);
            Some(Ratio {
                numerator,
                denominator,
                total: total.to_string(),
                divisor: divisor.to_string(),
                value: (divisor != 0).then(|| total as f64 / divisor as f64),
            })
        })
        .collect()
}

impl Workload {
    pub fn route(counters: &Counters, len: usize) -> Self {
        let markers = MARKERS
            .iter()
            .filter_map(|&(group, counter)| {
                let total = sum(counters.get(counter)?);
                (total > 0).then_some(Marker {
                    group,
                    counter,
                    factor: 1.,
                    per_frame: total as f64 / len as f64,
                })
            })
            .collect();
        Self {
            markers,
            ratios: ratios(counters, 0..len),
        }
    }

    // Keep one representative per device so a family of related counters
    // can't crowd out a second kind of work in a mixed scene.
    pub fn window(&self, counters: &Counters, range: Range<usize>) -> Self {
        let mut markers: Vec<_> =
            self.markers
                .iter()
                .filter_map(|m| {
                    let values = &counters[m.counter][range.clone()];
                    let per_frame = sum(values) as f64 / values.len() as f64;
                    let factor = per_frame / m.per_frame;
                    (factor >= 1.5 && values.iter().filter(|&&v| v > 0).take(5).count() == 5)
                        .then_some(Marker {
                            counter: m.counter,
                            group: m.group,
                            per_frame,
                            factor,
                        })
                })
                .collect();
        markers.sort_by(|a, b| b.factor.total_cmp(&a.factor));
        let mut seen = super::BTreeSet::new();
        markers.retain(|m| seen.insert(m.group));
        Self {
            markers,
            ratios: ratios(counters, range),
        }
    }
}
