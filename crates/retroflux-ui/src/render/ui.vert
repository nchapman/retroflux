#version 100
attribute vec4 bounds;
attribute vec4 visible;
attribute vec2 viewport;
attribute vec4 atlas;
attribute float radius;
attribute vec4 color;
attribute vec2 corner;
attribute vec4 transform;

varying mediump vec4 edges;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec4 shape;
#else
varying mediump vec4 shape;
#endif
varying mediump vec3 source;
varying lowp vec4 tint;
varying mediump vec4 effects;

void main() {
    vec2 pixel = mix(floor(visible.xy), ceil(visible.zw), corner);
    gl_Position = vec4(pixel / viewport * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
    // Interpolate edge distances, not absolute screen coordinates: ES 2
    // fragment floats need not have enough precision for a large viewport.
    edges = vec4(pixel - visible.xy, visible.zw - pixel);
    vec2 local = pixel - bounds.xy;
    local = vec2(dot(local, transform.xy), local.y * transform.x - local.x * transform.y);
    effects = vec4(transform.zw, local.y / bounds.w, 2.0 * atlas.y + atlas.w);
    vec2 extent = bounds.zw * 0.5;
    shape = vec4(local - extent, extent);
    vec2 texel = local * atlas.zw / bounds.zw;
    source = vec3((atlas.xy + texel) / 1024.0,
                  min(radius, min(extent.x, extent.y)));
    tint = color;
}
