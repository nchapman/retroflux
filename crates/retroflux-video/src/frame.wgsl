struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

// Cover the viewport with a single triangle. Row zero belongs at the top.
@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = array(vec2f(0, 0), vec2f(2, 0), vec2f(0, 2))[index];
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@group(0) @binding(0) var pixels: texture_2d<f32>;

fn nearest(uv: vec2f) -> vec4f {
    let size = textureDimensions(pixels);
    let texel = min(vec2u(uv * vec2f(size)), size - vec2u(1));
    return textureLoad(pixels, texel, 0);
}

// Each pipeline supplies its own effect function, including the plain blit.
@fragment fn fragment(input: Vertex) -> @location(0) vec4f {
    return effect(input.uv);
}
