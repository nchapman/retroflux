#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform sampler2D atlas_texture;
varying mediump vec4 edges;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec4 shape;
varying highp vec3 aperture;
#else
varying mediump vec4 shape;
varying mediump vec3 aperture;
#endif
varying mediump vec3 source;
varying lowp vec4 tint;
varying mediump vec4 effects;

void main() {
    if (aperture.z > 0.0 && dot(aperture.xy, aperture.xy) < aperture.z * aperture.z) discard;
    vec2 overlap = min(edges.xy, 0.5) + min(edges.zw, 0.5);
    float coverage = overlap.x * overlap.y;
    vec4 color = tint;
    float radius = source.z;
    if (radius < 0.0) {
        vec2 uv = source.xy;
        if (radius < -1.0) {
            if (any(lessThan(shape.xy, -shape.zw)) || any(greaterThanEqual(shape.xy, shape.zw))) discard;
            coverage *= mix(effects.x, effects.y, effects.z);
            // Mirror after nearest sampling, relative to this packed region.
            if (radius == -2.0) uv.y = (effects.w - floor(uv.y * 1024.0) - 0.5) / 1024.0;
        }
        color *= texture2D(atlas_texture, uv);
    } else if (radius > 0.0) {
        vec2 q = abs(shape.xy) - shape.zw + radius;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
        coverage = min(coverage, max(0.5 - d, 0.0));
    }
    gl_FragColor = vec4(color.rgb, color.a * coverage);
}
