#version 100
precision mediump float;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 uv;
#else
varying mediump vec2 uv;
#endif
uniform sampler2D pixels;
void main() {
    gl_FragColor = vec4(texture2D(pixels, uv).rgb, 1.0);
}
