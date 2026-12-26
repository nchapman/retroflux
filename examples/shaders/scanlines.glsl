#version 120
#pragma parameter DARKEN "Scanline darkness" 0.35 0.0 1.0 0.05

#if defined(VERTEX)
attribute vec4 VertexCoord;
attribute vec2 TexCoord;
uniform mat4 MVPMatrix;
varying vec2 uv;
void main() {
    gl_Position = MVPMatrix * VertexCoord;
    uv = TexCoord;
}
#elif defined(FRAGMENT)
uniform sampler2D Texture;
uniform vec2 OutputSize;
varying vec2 uv;
#ifdef PARAMETER_UNIFORM
uniform float DARKEN;
#else
#define DARKEN 0.35
#endif
void main() {
    // GL window coordinates start at the lower left.
    float row = mod(floor(OutputSize.y - gl_FragCoord.y), 2.0);
    gl_FragColor = vec4(texture2D(Texture, uv).rgb * (1.0 - row * DARKEN), 1.0);
}
#endif
