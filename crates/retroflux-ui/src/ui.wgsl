@group(0) @binding(0) var atlas_texture: texture_2d<f32>;
override srgb: bool = false;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) bounds: vec4f,
    @location(1) @interpolate(flat) visible: vec4f,
    @location(2) @interpolate(flat) atlas: vec4f,
    @location(3) @interpolate(flat) radius: f32,
    @location(4) @interpolate(flat) color: vec4f,
    @location(5) @interpolate(flat) transform: vec4f,
    @location(6) @interpolate(flat) aperture: vec3f,
}

@vertex fn vertex(
    @builtin(vertex_index) index: u32,
    @location(0) bounds: vec4f,
    @location(1) visible: vec4f,
    @location(2) viewport: vec3f,
    @location(3) atlas: vec4f,
    @location(4) radius: f32,
    @location(5) color: vec4f,
    @location(6) transform: vec4f,
) -> Vertex {
    // Rasterize every touched pixel; the fragment computes fractional coverage.
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    let pixel = mix(floor(visible.xy), ceil(visible.zw), corner);
    let ndc = pixel / viewport.xy * vec2f(2, -2) + vec2f(-1, 1);
    var rgb = color.rgb;
    if srgb {
        rgb = select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    }
    let aperture = vec3f(viewport.xy * 0.5, viewport.z * viewport.z);
    return Vertex(vec4f(ndc, 0, 1), bounds, visible, atlas, radius, vec4f(rgb, color.a), transform, aperture);
}

@fragment fn fragment(input: Vertex) -> @location(0) vec4f {
    let pixel = input.position.xy;
    if input.aperture.z > 0.0 {
        let delta = pixel - input.aperture.xy;
        if dot(delta, delta) < input.aperture.z { discard; }
    }
    let overlap = min(pixel + 0.5, input.visible.zw) - max(pixel - 0.5, input.visible.xy);
    var coverage = overlap.x * overlap.y;
    var color = input.color;
    let local = pixel - input.bounds.xy;
    if input.radius < 0.0 {
        // Map pixel centers from the unclipped box. Glyphs are always 1:1.
        let size = input.bounds.zw;
        var texel: vec2i;
        if input.radius == -1.0 {
            texel = vec2i(local * input.atlas.zw / size);
        } else {
            let t = input.transform;
            var uv = local;
            if any(t.xy != vec2f(1, 0)) {
                uv = vec2f(dot(local, t.xy), local.y * t.x - local.x * t.y);
                if any(uv < vec2f(0)) || any(uv >= size) { discard; }
                texel = min(vec2i(uv * (input.atlas.zw / size)), vec2i(input.atlas.zw) - 1);
            } else {
                texel = vec2i(local * input.atlas.zw / size);
            }
            if input.radius == -2.0 { texel.y = i32(input.atlas.w) - 1 - texel.y; }
            coverage *= mix(t.z, t.w, uv.y / size.y);
        }
        color *= textureLoad(atlas_texture, vec2i(input.atlas.xy) + texel, 0);
    } else if input.radius > 0.0 {
        let extent = input.bounds.zw * 0.5;
        let radius = min(input.radius, min(extent.x, extent.y));
        let q = abs(local - extent) - extent + radius;
        let distance = length(max(q, vec2f(0))) + min(max(q.x, q.y), 0.0) - radius;
        coverage = min(coverage, max(0.5 - distance, 0.0));
    }
    return vec4f(color.rgb, color.a * coverage);
}
