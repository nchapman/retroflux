//! WGSL shared by the wgpu and native presentation paths.

/// Plain, nearest-neighbor presentation without a screen effect.
pub const NEAREST: &str = "fn effect(uv: vec2f) -> vec4f { return nearest(uv); }";

/// Add the frame texture, sampling helper and vertex/fragment entry points.
pub fn source(effect: &str) -> String {
    format!("{}\n{effect}", include_str!("frame.wgsl"))
}
