use super::*;
mod compat;
use std::path::{Path, PathBuf};

#[test]
#[ignore = "requires a GPU; set RETROFLUX_SLANG_SHADERS to test the libretro corpus"]
fn real_presets_compile_and_render() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let mut renderer = Renderer::new(&adapter, wgpu::TextureFormat::Rgba8Unorm)?;
    let mut paths = vec![
        example().with_extension("slang"),
        example(),
        example().with_extension("glsl"),
        example().with_extension("glslp"),
    ];
    if let Some(root) = std::env::var_os("RETROFLUX_SLANG_SHADERS") {
        let root = PathBuf::from(root);
        for path in [
            "nearest",
            "bilinear",
            "crt/crt-lottes",
            "crt/crt-geom",
            "crt/crt-easymode",
            "scanlines/scanline",
            "pixel-art-scaling/sharp-bilinear",
            "anti-aliasing/fxaa",
            "anti-aliasing/smaa",
            "blurs/dual_filter_bloom_fastest",
            "crt/crt-royale",
            "crt/crt-guest-advanced",
        ] {
            paths.push(root.join(path).with_extension("slangp"));
        }
    }
    if let Some(root) = std::env::var_os("RETROFLUX_GLSL_SHADERS") {
        let root = PathBuf::from(root);
        paths.push(root.join("stock.glsl"));
        for path in [
            "nearest",
            "bilinear",
            "crt/crt-pi",
            "crt/crt-geom",
            "crt/crt-lottes",
            "crt/crt-easymode",
            "scanlines/scanline",
            "anti-aliasing/fxaa",
            "motionblur/mix_frames",
            "crt/crt-guest-dr-venom-fast",
            "xbr/super-4xbr-3d-4p",
            "interpolation/quilez",
            "sharpen/adaptive-sharpen",
            "crt/crtglow_gauss",
            "interpolation/sharp-bilinear-2x-prescale",
        ] {
            paths.push(root.join(path).with_extension("glslp"));
        }
    }
    let mut errors = Vec::new();
    for path in paths {
        eprintln!("Shader: {}", path.display());
        if let Err(e) = renderer.set_shader_preset(&path) {
            errors.push(e.to_string());
            continue;
        }
        renderer.upload((8, 8, [RED, GREEN, BLUE, GREY].repeat(16).as_flattened()))?;
        draw(&mut renderer, (32, 24))?;
        draw(&mut renderer, (16, 12))?;
        if !renderer.slang.as_ref().is_some_and(|chain| chain.enabled()) {
            errors.push(format!("{} fell back to unfiltered video", path.display()));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

#[test]
fn excessive_lut_count_is_rejected_before_decoding() -> Result<()> {
    let dir = temporal()?;
    let path = dir.path().join("many.slangp");
    let names: Vec<_> = (0..65).map(|i| format!("Palette{i}")).collect();
    let mut preset = format!(
        "shaders = 1\nshader0 = first.slang\ntextures = \"{}\"\n",
        names.join(";")
    );
    for name in names {
        preset.push_str(&format!("{name} = lut.png\n"));
    }
    std::fs::write(&path, preset)?;
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    assert!(
        renderer
            .set_shader_preset(&path)
            .unwrap_err()
            .to_string()
            .contains("64 lookup textures")
    );
    Ok(())
}

#[test]
fn oversized_target_falls_back_without_losing_the_frame() -> Result<()> {
    let dir = temporal()?;
    std::fs::write(
        dir.path().join("huge.slangp"),
        "shaders = 1\nshader0 = first.slang\nscale_type0 = absolute\nscale0 = 999999\n",
    )?;
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    renderer.set_shader_preset(&dir.path().join("huge.slangp"))?;
    renderer.upload((2, 2, &RED.repeat(4)))?;
    draw(&mut renderer, (4, 4))?;
    draw(&mut renderer, (6, 6))?;
    Ok(())
}

fn temporal() -> Result<tempfile::TempDir> {
    use std::fs::write;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root.join("base.slangp"),
        r#"shaders = 2
shader0 = first.slang
alias0 = Reduced
mipmap_input0 = true
scale_type_x0 = absolute
scale_x0 = 4
scale_type_y0 = source
scale_y0 = 0.5
float_framebuffer0 = true
shader1 = next.slang
frame_count_mod1 = 2
textures = Palette
Palette = lut.png
Palette_mipmap = true
Palette_wrap_mode = clamp_to_edge
"#,
    )?;
    write(
        root.join("test.slangp"),
        "#reference \"base.slangp\"\nGAIN = 0.5\n",
    )?;
    ::image::RgbaImage::from_pixel(2, 2, ::image::Rgba([0, 255, 0, 255]))
        .save(root.join("lut.png"))?;
    write(
        root.join("common.inc"),
        r#"
layout(std140,set=0,binding=0) uniform UBO { mat4 MVP; } global;
#pragma stage vertex
layout(location=0) in vec4 Position;
layout(location=1) in vec2 TexCoord;
layout(location=0) out vec2 uv;
void main(){ gl_Position=global.MVP*Position; uv=TexCoord; }
#pragma stage fragment
layout(location=0) in vec2 uv;
layout(location=0) out vec4 color;
layout(set=0,binding=2) uniform sampler2D Source;
"#,
    )?;
    write(
        root.join("first.slang"),
        r#"#version 450
#include "common.inc"
void main(){color=textureLod(Source,uv,1.0);}
"#,
    )?;
    write(
        root.join("next.slang"),
        r#"#version 450
#pragma parameter GAIN "Intensity" 1.0 0.0 1.0 0.05
#include "common.inc"
layout(push_constant) uniform Push {
    vec4 ReducedSize; vec4 OutputSize; vec4 FinalViewportSize;
    uint FrameCount; float GAIN;
} params;
layout(set=0,binding=3) uniform sampler2D ReducedFeedback;
layout(set=0,binding=4) uniform sampler2D OriginalHistory1;
layout(set=0,binding=5) uniform sampler2D Palette;
void main(){
    if(params.ReducedSize.xy!=vec2(4,1) || params.OutputSize!=params.FinalViewportSize){color=vec4(1);return;}
    color=vec4(texture(Source,uv).r*params.GAIN, texture(ReducedFeedback,uv).r*textureLod(Palette,uv,1.0).g,
        texture(OriginalHistory1,uv).r, float(params.FrameCount));
}
"#,
    )?;
    Ok(dir)
}

#[test]
fn temporal_preset_accepts_resize_repeat_and_reset() -> Result<()> {
    let dir = temporal()?;
    let (mut presenter, _) =
        Presenter::offscreen(&noop_adapter()?, wgpu::TextureFormat::Rgba8Unorm, (4, 4))?;
    presenter.set_shader_preset(&dir.path().join("test.slangp"))?;
    let renderer = &mut presenter.renderer;
    for i in 0..4 {
        renderer.upload((2, 2, [RED, BLACK, RED, BLACK].as_flattened()))?;
        draw(renderer, (4, 4))?;
        draw(renderer, (4, 4))?;
        draw(renderer, (6 + i, 6 + i))?;
    }
    presenter.clear_frame();
    presenter.renderer.upload((2, 2, &RED.repeat(4)))?;
    draw(&mut presenter.renderer, (4, 4))?;
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn mipmaps_alias_feedback_and_history_advance_only_on_new_images() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temporal()?;
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (mut presenter, target) =
        Presenter::offscreen(&adapter, wgpu::TextureFormat::Rgba8Unorm, (2, 2))?;
    presenter.set_shader_preset(&dir.path().join("test.slangp"))?;
    let sample = |renderer: &mut Renderer| -> Result<[u8; 8]> {
        renderer.render(
            &target.create_view(&Default::default()),
            (2, 2),
            SQUARE,
            Scale::Fit,
        )?;
        let buffer = readback(renderer, &target)?;
        Ok(buffer.slice(..).get_mapped_range()?[..8].try_into()?)
    };
    let renderer = &mut presenter.renderer;
    renderer.upload((2, 2, [RED, BLACK, RED, BLACK].as_flattened()))?;
    assert_eq!(sample(renderer)?, [64, 0, 0, 0, 64, 0, 0, 0]);
    renderer.upload((2, 2, &BLACK.repeat(4)))?;
    let second = [0, 128, 255, 255, 0, 128, 0, 255];
    assert_eq!(sample(renderer)?, second);
    draw(renderer, (6, 6))?;
    assert_eq!(sample(renderer)?, second);
    renderer.upload((2, 2, &RED.repeat(4)))?;
    assert_eq!(sample(renderer)?, [128, 0, 0, 0, 128, 0, 0, 0]);
    presenter.clear_frame();
    presenter.renderer.upload((2, 2, &BLACK.repeat(4)))?;
    assert_eq!(sample(&mut presenter.renderer)?, [0; 8]);
    Ok(())
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shaders/scanlines.slangp")
}

#[test]
fn preset_replaces_wgsl_only_after_compilation() -> Result<()> {
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    renderer.upload((1, 1, &RED))?;
    renderer.set_shader_passes(&[SWAP])?;
    assert!(
        renderer
            .set_shader_preset(Path::new("absent.slangp"))
            .is_err()
    );
    draw(&mut renderer, (4, 4))?;
    renderer.set_shader_preset(&example())?;
    draw(&mut renderer, (4, 4))?;
    assert!(
        renderer
            .set_shader_preset(&example().with_extension("wgsl"))
            .is_err()
    );
    assert!(renderer.slang.is_some());
    draw(&mut renderer, (6, 4))?;
    renderer.set_shader_passes(&[])?;
    assert!(renderer.slang.is_none());
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn scanline_preset_preserves_orientation_and_encoded_midtone_values() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    for path in [example(), example().with_extension("glslp")] {
        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ] {
            let mut renderer = Renderer::new(&adapter, format)?;
            renderer.set_shader_preset(&path)?;
            renderer.upload((2, 2, [RED, GREEN, BLUE, GREY].as_flattened()))?;
            let target = render_target(&renderer, format, 6, 4);
            renderer.render(
                &target.create_view(&Default::default()),
                (6, 4),
                SQUARE,
                Scale::Integer,
            )?;
            let buffer = readback(&renderer, &target)?;
            let pixels = buffer.slice(..).get_mapped_range()?;
            for (y, row) in pixels
                .as_chunks::<{ STRIDE as usize }>()
                .0
                .iter()
                .enumerate()
            {
                let [a, b] = if y < 2 { [RED, GREEN] } else { [BLUE, GREY] };
                let mut expected = [BLACK, a, a, b, b, BLACK];
                if y % 2 == 1 {
                    for pixel in &mut expected {
                        for c in &mut pixel[..3] {
                            *c = c.div_ceil(2);
                        }
                    }
                }
                assert_eq!(
                    &row[..24],
                    expected.as_flattened(),
                    "{path:?}, {format:?}, row {y}"
                );
            }
        }
    }
    Ok(())
}
