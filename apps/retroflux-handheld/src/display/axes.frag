#version 100
precision highp float;
varying vec2 uv;
uniform sampler2D pixels;
uniform highp sampler2D coordinates;
// Horizontal and vertical coordinates share one row, padded to equal length.
uniform vec4 grid;
void main() {
    vec2 p = uv * grid.xy;
    vec2 sampleUV = vec2(texture2D(coordinates, vec2(p.x, 0.5)).x,
                         texture2D(coordinates, vec2(p.y, 0.5)).y);
    gl_FragColor = vec4(texture2D(pixels, sampleUV).rgb, 1.0);
}
