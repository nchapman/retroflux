struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

// Cover the viewport with a single triangle. Row zero belongs at the top.
@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    // Avoid a dynamically indexed local array: Naga 31 emits ArrayStride
    // on the function-local SPIR-V variable, invalid on Vulkan.
    // first_vertex selects a triangle without another binding or pipeline.
    let corner = index % 3u;
    let uv = vec2f(select(0., 2., corner == 1u), select(0., 2., corner == 2u));
    var source = uv;
    switch index / 3u {
        case 1u: { source = vec2f(1. - uv.y, uv.x); }
        case 2u: { source = vec2f(1.) - uv; }
        case 3u: { source = vec2f(uv.y, 1. - uv.x); }
        default: {}
    }
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), source);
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
