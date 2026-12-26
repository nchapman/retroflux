use super::*;
use std::fs::write;

fn fixture() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root.join("two.glslp"),
        r#"shaders = 2
shader0 = tint.glsl
alias0 = Tint
feedback_pass = 0
shader1 = combine.glsl
GAIN = 0.5
"#,
    )?;
    let vertex = r#"#version 120
#ifdef VERTEX
attribute vec4 rubyVertexCoord;
attribute vec4 rubyTexCoord;
uniform mat4 rubyMVPMatrix;
varying vec2 uv;
void main() { uv=rubyTexCoord.xy; gl_Position=rubyMVPMatrix*rubyVertexCoord; }
#elif defined(FRAGMENT)
varying vec2 uv;
"#;
    write(
        root.join("tint.glsl"),
        format!(
            "{vertex}{}",
            r#"
#pragma parameter GAIN "Red gain" 1.0 0.0 1.0 0.1
uniform sampler2D rubyTexture;
uniform float GAIN;
void main() { gl_FragColor=texture2D(rubyTexture,uv)*GAIN; }
#endif
"#
        ),
    )?;
    write(
        root.join("combine.glsl"),
        format!(
            "{vertex}{}",
            r#"
#ifdef Tint_ALIAS
uniform sampler2D TintTexture;
#endif
uniform sampler2D PassPrev1Texture;
uniform sampler2D PassPrev2Texture;
uniform sampler2D PrevTexture;
uniform sampler2D FeedbackTexture;
uniform vec2 Pass1InputSize;
uniform vec2 OrigTextureSize;
uniform int FrameCount;
void main() {
    if (Pass1InputSize!=OrigTextureSize || texture2D(TintTexture,uv)!=texture2D(PassPrev1Texture,uv)) {
        gl_FragColor=vec4(1.0);
    } else {
        gl_FragColor=vec4(texture2D(TintTexture,uv).r,texture2D(PassPrev2Texture,uv).r,
            texture2D(FeedbackTexture,uv).r, texture2D(PrevTexture,uv).r*float(FrameCount));
    }
}
#endif
"#
        ),
    )?;
    Ok(dir)
}

#[test]
fn multi_pass_glsl_loads_and_rejects_an_invalid_replacement() -> Result<()> {
    let dir = fixture()?;
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    renderer.set_shader_preset(&dir.path().join("two.glslp"))?;
    let invalid = dir.path().join("bad.glsl");
    write(
        &invalid,
        "#ifdef FRAGMENT\nuniform sampler2D Pass2Texture;\nvoid main(){gl_FragColor=texture2D(Pass2Texture,vec2(0.0));}\n#endif",
    )?;
    let error = renderer
        .set_shader_preset(&invalid)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Pass2"), "{error}");
    renderer.upload((1, 1, &RED))?;
    draw(&mut renderer, (4, 4))?;
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn glsl_previous_input_is_distinct_from_previous_pass_output() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = fixture()?;
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (mut presenter, target) =
        Presenter::offscreen(&adapter, wgpu::TextureFormat::Rgba8Unorm, (2, 2))?;
    presenter.set_shader_preset(&dir.path().join("two.glslp"))?;
    let renderer = &mut presenter.renderer;
    for (source, expected) in [(RED, [128, 255, 0, 0]), (BLACK, [0, 0, 128, 255])] {
        renderer.upload((2, 2, &source.repeat(4)))?;
        renderer.render(
            &target.create_view(&Default::default()),
            (2, 2),
            SQUARE,
            Scale::Fit,
        )?;
        let buffer = readback(renderer, &target)?;
        let pixels = buffer.slice(..).get_mapped_range()?;
        assert_eq!(&pixels[..4], &expected);
    }
    Ok(())
}
