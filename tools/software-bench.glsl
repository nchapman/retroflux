#version 100
precision highp float;
varying highp vec2 uv;
#ifdef VERTEX
attribute vec4 VertexCoord;
attribute vec4 TexCoord;
uniform mat4 MVPMatrix;
void main(){gl_Position = MVPMatrix * VertexCoord; uv = TexCoord.xy;}
#else
uniform sampler2D Texture;
uniform vec2 InputSize,OutputSize,TextureSize;
void main(){
 vec3 color = texture2D(Texture,uv).rgb;
 float strength = 0.24 * (1.0 - smoothstep(0.25, 0.75, InputSize.y / OutputSize.y));
 float band = 0.5 - 0.5 * sin(6.2831853 * fract(uv.y * TextureSize.y));
 gl_FragColor=vec4(color*(1.0-strength*band),1.0);
}
#endif
