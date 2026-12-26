#version 100
#ifndef GL_FRAGMENT_PRECISION_HIGH
// Mediump can lose pixel boundaries before the coverage calculation.
#error Fractional coverage requires fragment highp
#endif
precision highp float;
varying vec2 uv;
uniform sampler2D pixels;
// Texture dimensions and full picture dimensions, both in source axes.
uniform vec4 grid;
void main() {
    vec2 size = grid.xy;
    vec2 extent = grid.zw;
    // Snap the varying back to the output pixel center before magnifying
    // interpolation error. No derivatives are required on GLES 2.
    vec2 center = (floor(uv * extent) + 0.5) * (size / extent);
    vec2 edge = floor(center + 0.5);
    vec2 offset = clamp((center - edge) * max(extent / size, 1.0), -0.5, 0.5);
    gl_FragColor = vec4(texture2D(pixels, (edge + offset) / size).rgb, 1.0);
}
