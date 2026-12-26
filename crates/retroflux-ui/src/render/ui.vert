#version 100
attribute vec4 bounds;
attribute vec4 visible;
attribute vec3 viewport;
attribute vec4 atlas;
attribute float radius;
attribute vec4 color;
attribute vec2 corner;
attribute vec4 transform;

varying mediump vec4 edges;
varying lowp vec4 tint;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec4 shape;
varying highp vec3 aperture;
// A half-precision UV can round to the next texel in a 1024-wide atlas.
varying highp vec3 source;
#else
varying mediump vec4 shape;
varying mediump vec3 aperture;
varying mediump vec3 source;
#endif
varying mediump vec4 effects;

void main() {
    vec2 pixel = mix(floor(visible.xy), ceil(visible.zw), corner);
    gl_Position = vec4(pixel / viewport.xy * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
    // Interpolate edge distances, not absolute screen coordinates: ES 2
    // fragment floats need not have enough precision for a large viewport.
    // Scale before squaring to keep handheld distances in mediump range.
    aperture = vec3(pixel - viewport.xy * 0.5, viewport.z) / 64.0;
    edges = vec4(pixel - visible.xy, visible.zw - pixel);
    vec2 local = pixel - bounds.xy;
    local = vec2(dot(local, transform.xy), local.y * transform.x - local.x * transform.y);
    effects = vec4(transform.zw, local.y / bounds.w, 2.0 * atlas.y + atlas.w);
    vec2 extent = bounds.zw * 0.5;
    shape = vec4(local - extent, extent);
#ifdef GL_FRAGMENT_PRECISION_HIGH
    // Keep rounded corners independent of varying interpolation precision.
    if (radius > 0.0)
        shape.xy = vec2(bounds.x + extent.x, viewport.y - bounds.y - extent.y);
#endif
    vec2 texel = local * atlas.zw / bounds.zw;
    source = vec3((atlas.xy + texel) / 1024.0,
                  min(radius, min(extent.x, extent.y)));
    tint = color;
}
