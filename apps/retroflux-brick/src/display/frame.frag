#version 100
precision mediump float;
varying mediump vec2 uv;
uniform sampler2D pixels;
uniform vec2 rows;
void main() {
    vec3 color = texture2D(pixels, uv).rgb;
    // Source rows per output pixel replaces fwidth on baseline ES 2.
    if (rows.x > 0.0) {
        float strength = 0.24 * (1.0 - smoothstep(0.25, 0.75, rows.x / rows.y));
        float band = 0.5 - 0.5 * sin(6.2831853 * fract(uv.y * rows.x));
        color *= 1.0 - strength * band;
    }
    gl_FragColor = vec4(color, 1.0);
}
