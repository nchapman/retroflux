#version 100
attribute vec2 position;
uniform mat2 direction;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 uv;
varying highp float strength;
uniform highp vec2 rows;
#else
varying mediump vec2 uv;
varying mediump float strength;
uniform mediump vec2 rows;
#endif
void main() {
    // Only the scanline fragment consumes this draw-wide value. Preserve
    // GPU division rounding without evaluating smoothstep per pixel.
    strength = 0.24 * (1.0 - smoothstep(0.25, 0.75, rows.x / max(rows.y, 1.0)));
    gl_Position = vec4(position, 0.0, 1.0);
    uv = direction * position + 0.5;
}
