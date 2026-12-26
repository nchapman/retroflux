#version 450
#pragma parameter DARKEN "Scanline darkness" 0.35 0.0 1.0 0.05

layout(std140, set = 0, binding = 0) uniform Frame {
    mat4 MVP;
    float DARKEN;
} frame;

#pragma stage vertex
layout(location = 0) in vec4 Position;
layout(location = 1) in vec2 TexCoord;
layout(location = 0) out vec2 uv;
void main() {
    gl_Position = frame.MVP * Position;
    uv = TexCoord;
}

#pragma stage fragment
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 color;
layout(set = 0, binding = 2) uniform sampler2D Source;
void main() {
    float row = mod(floor(gl_FragCoord.y), 2.0);
    color = vec4(texture(Source, uv).rgb * (1.0 - row * frame.DARKEN), 1.0);
}
