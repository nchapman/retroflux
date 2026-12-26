#version 100
precision highp float;
varying vec2 uv;
uniform sampler2D pixels;
uniform highp sampler2D coordinates;
// Tile counts and their reciprocals. The nearest lookup wraps at each tile.
uniform vec4 grid;
void main() {
    vec2 tile = uv * grid.xy;
    vec2 sampleUV = floor(tile) * grid.zw + texture2D(coordinates, tile).xy;
    gl_FragColor = vec4(texture2D(pixels, sampleUV).rgb, 1.0);
}
