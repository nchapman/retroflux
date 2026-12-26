//! WGSL shared by the wgpu and native presentation paths.

/// Plain, nearest-neighbor presentation without a screen effect.
pub const NEAREST: &str = "fn effect(uv: vec2f) -> vec4f { return nearest(uv); }";

/// Stock fractional draw. Bind a clamped linear sampler at group 1, binding 0.
/// Custom effects retain their single-texture layout and original input.
pub const COVERAGE: &str = include_str!("presenter/coverage.wgsl");

/// Compare the full, unclipped picture in source axes (undo quarter turns)
/// with the submitted texture, not the core's nominal geometry.
pub fn fractional((w, h): (u32, u32), viewport: (u32, u32)) -> bool {
    !viewport.0.is_multiple_of(w) || !viewport.1.is_multiple_of(h)
}

/// Add the frame texture, sampling helper and vertex/fragment entry points.
pub fn source(effect: &str) -> String {
    format!("{}\n{effect}", include_str!("frame.wgsl"))
}
