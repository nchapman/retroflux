// Darken the lower part of each source row, fading out at small scales.
fn effect(uv: vec2f) -> vec4f {
    let row = uv.y * f32(textureDimensions(pixels).y);
    let strength = 0.24 * (1.0 - smoothstep(0.25, 0.75, fwidth(row)));
    let band = 0.5 - 0.5 * sin(6.2831853 * row);
    return vec4f(nearest(uv).rgb * (1.0 - strength * band), 1.0);
}
