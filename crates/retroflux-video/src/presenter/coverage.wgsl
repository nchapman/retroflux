// Only the stock fractional draw binds this sampler. The original frame
// remains available to custom passes and future redraws at any scale.
@group(1) @binding(0) var linear_filter: sampler;

fn effect(uv: vec2f) -> vec4f {
    let size = vec2f(textureDimensions(pixels));
    let center = uv * size;
    // In source texels, one display pixel covers fwidth(center). This also
    // works after quarter turns. During enlargement it crosses at most one
    // boundary per axis. Move the hardware sample away from edges until its
    // linear weights equal the covered fractions. A reduced axis uses ordinary
    // linear filtering, not the enlargement formula with a footprint > 1.
    let footprint = min(fwidth(center), vec2f(1.0));
    let edge = floor(center + 0.5);
    let offset = clamp((center - edge) / footprint, vec2f(-0.5), vec2f(0.5));
    return textureSampleLevel(pixels, linear_filter, (edge + offset) / size, 0.0);
}
