struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

// As in retroflux-video/frame.wgsl, row zero is at the top. Naga converts
// WGSL clip-space Y to Vulkan's positive-height viewport convention.
@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(select(0., 2., index == 1u), select(0., 2., index == 2u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

struct Frame {
    size: vec2u,
    flip: u32,
    encode_mask: u32,
}

var<immediate> frame: Frame;
@group(0) @binding(0) var pixels: texture_2d<f32>;

@fragment fn fragment(input: Vertex) -> @location(0) vec4f {
    // Flip within the active rectangle, not the backing image.
    let last = frame.size - vec2u(1);
    var texel = min(vec2u(input.uv * vec2f(frame.size)), last);
    if frame.flip != 0u {
        texel.y = last.y - texel.y;
    }
    var rgb = textureLoad(pixels, texel, 0).rgb;
    if frame.encode_mask != 0u {
        // Undo the sRGB view's automatic decode for the raw UNORM target.
        let encoded = select(12.92 * rgb, 1.055 * pow(rgb, vec3f(1. / 2.4)) - 0.055,
                             rgb > vec3f(0.0031308));
        let mask = vec3u(frame.encode_mask) & vec3u(1, 2, 4);
        rgb = select(rgb, encoded, mask != vec3u(0));
    }
    return vec4f(rgb, 1.);
}

// Physical coordinates rather than UVs: clipping a stale menu on resize
// must not scale its remaining pixels. The first two words hold its origin.
@fragment fn overlay(input: Vertex) -> @location(0) vec4f {
    return textureLoad(pixels, vec2u(input.position.xy) - frame.size, 0);
}
