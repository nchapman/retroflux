#version 100
attribute vec2 position;
uniform mat2 direction;
varying mediump vec2 uv;
void main() {
    gl_Position = vec4(position, 0.0, 1.0);
    uv = direction * position + 0.5;
}
