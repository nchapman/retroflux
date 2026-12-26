#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
varying highp vec2 uv;
varying highp float strength;
#else
precision mediump float;
varying mediump vec2 uv;
varying mediump float strength;
#endif
uniform sampler2D pixels;
uniform vec2 rows;
void main() {
    vec3 color = texture2D(pixels, uv).rgb;
    float band = 0.5 - 0.5 * sin(6.2831853 * fract(uv.y * rows.x));
    color *= 1.0 - strength * band;
    gl_FragColor = vec4(color, 1.0);
}
