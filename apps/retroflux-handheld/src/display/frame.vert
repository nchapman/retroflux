#version 100
attribute vec2 position;
uniform mat2 direction;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 uv;
#else
varying mediump vec2 uv;
#endif
void main() {
    gl_Position = vec4(position, 0.0, 1.0);
    uv = direction * position + 0.5;
}
