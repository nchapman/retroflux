use super::*;
use std::fs::write;

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn glsl_constant_folding_preserves_float_operands() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("luma.glsl");
    // In libretro's GLSL FXAA a one-bit change in this luma coefficient
    // flips the direction selected for symmetric edges.
    write(
        &path,
        r#"#version 330
#ifdef VERTEX
in vec4 VertexCoord;
uniform mat4 MVPMatrix;
void main(){gl_Position=MVPMatrix*VertexCoord;}
#else
out vec4 color;
void main(){
    uint bits = floatBitsToUint(0.587 / 0.299);
    color = vec4(float(bits & 255u) / 255.0,0.0,0.0,1.0);
}
#endif"#,
    )?;
    let mut renderer = gpu_renderer()?;
    renderer.set_shader_preset(&path)?;
    renderer.upload((1, 1, &BLACK))?;
    let expected = (0.587_f32 / 0.299_f32).to_bits() as u8;
    assert_eq!(pixel(&mut renderer, (1, 1), SQUARE)?[0], expected);
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn glsl_sampling_honors_wrap_modes_and_truncates_intermediate_sizes() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("edge.glslp");
    write(
        dir.path().join("copy.glsl"),
        r#"
#ifdef VERTEX
attribute vec4 VertexCoord;
attribute vec2 TexCoord;
uniform mat4 MVPMatrix;
varying vec2 uv;
void main(){gl_Position=MVPMatrix*VertexCoord;uv=TexCoord;}
#else
uniform vec2 TextureSize;
uniform sampler2D Texture;
varying vec2 uv;
void main(){gl_FragColor=vec4(texture2D(Texture,uv).r,TextureSize.x/4.,0.,1.);}
#endif"#,
    )?;
    let mut renderer = gpu_renderer()?;
    let border = renderer
        .device
        .features()
        .contains(wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER);
    // RetroArch gl at 6x: the corner gets (7/12)^2 of the first texel
    // with a transparent border, or the full texel with edge clamping.
    for (pass, extra, side) in [
        (0, "", 2),
        (1, "scale_type0=source\nscale0=0.5\nshader1=copy.glsl\n", 5),
    ] {
        for (wrap, expected) in [
            ("", if border { 86 } else { 255 }),
            (&format!("wrap_mode{pass}=clamp_to_edge\n"), 255),
        ] {
            write(
                &path,
                format!(
                    "shaders={}\nshader0=copy.glsl\n{extra}filter_linear{pass}=true\n{wrap}",
                    pass + 1
                ),
            )?;
            renderer.set_shader_preset(&path)?;
            renderer.upload((side, side, &RED.repeat((side * side) as usize)))?;
            let [red, green, _, _] = pixel(&mut renderer, (12, 12), SQUARE)?;
            assert_eq!(green, 128);
            assert!(
                red.abs_diff(expected) <= 1,
                "pass {pass}, {wrap}: expected {expected}, got {red}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn glsl_unscaled_intermediate_honors_framebuffer_flags() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storage.glslp");
    let mut renderer = gpu_renderer()?;
    let shared = "#ifdef VERTEX\nattribute vec4 VertexCoord;\nuniform mat4 MVPMatrix;\nvoid main(){gl_Position=MVPMatrix*VertexCoord;}\n#else\n";
    write(
        dir.path().join("write.glsl"),
        format!("{shared}void main(){{gl_FragColor=vec4(0.001,2.,0.,1.);}}\n#endif"),
    )?;
    write(
        dir.path().join("read.glsl"),
        format!(
            "{shared}uniform sampler2D Texture;\nvoid main(){{vec4 c=texture2D(Texture,vec2(0.5));gl_FragColor=vec4(c.r*100.,c.g-1.,0.,1.);}}\n#endif"
        ),
    )?;
    for (flag, green) in [("srgb", 0), ("float", 255)] {
        write(
            &path,
            format!("shaders=2\nshader0=write.glsl\n{flag}_framebuffer0=true\nshader1=read.glsl\n"),
        )?;
        renderer.set_shader_preset(&path)?;
        renderer.upload((2, 2, &BLACK.repeat(4)))?;
        let actual = pixel(&mut renderer, (2, 2), SQUARE)?;
        assert!(
            (15..=35).contains(&actual[0]) && actual[1] == green,
            "{flag}: {actual:?}"
        );
    }
    Ok(())
}

#[test]
fn non_mipmapped_luts_submit_on_install_without_waiting_for_a_draw() -> Result<()> {
    let dir = temporal()?;
    let root = dir.path();
    let path = root.join("lut.slangp");
    write(
        &path,
        "shaders=1\nshader0=first.slang\ntextures=Palette\nPalette=lut.png\n",
    )?;
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    for _ in 0..3 {
        // The synchronous noop backend runs queued callbacks at submission.
        let (tx, rx) = std::sync::mpsc::channel();
        renderer.queue.on_submitted_work_done(move || {
            let _ = tx.send(());
        });
        renderer.set_shader_preset(&path)?;
        rx.try_recv()?;
        pass(
            root,
            "first.slang",
            "layout(set=0,binding=3) uniform sampler2D PassOutput2;\nvoid main(){color=texture(PassOutput2,uv);}",
        )?;
        assert!(renderer.set_shader_preset(&path).is_err());
        pass(
            root,
            "first.slang",
            "void main(){color=texture(Source,uv);}",
        )?;
    }
    Ok(())
}

fn gpu_renderer() -> Result<Renderer> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    Renderer::new(&adapter, wgpu::TextureFormat::Rgba8Unorm)
}

fn pixel(renderer: &mut Renderer, size: (u32, u32), geometry: Geometry) -> Result<[u8; 4]> {
    let target = render_target(renderer, renderer.output_format, size.0, size.1);
    renderer.render(
        &target.create_view(&Default::default()),
        size,
        geometry,
        Scale::Fit,
    )?;
    let buffer = readback(renderer, &target)?;
    Ok(buffer.slice(..).get_mapped_range()?[..4].try_into()?)
}

fn pass(dir: &Path, name: &str, fragment: &str) -> Result<()> {
    write(
        dir.join(name),
        format!("#version 450\n#include \"common.inc\"\n{fragment}\n"),
    )?;
    Ok(())
}

#[test]
fn feature_defines_are_available_to_standalone_and_preset_shaders() -> Result<()> {
    let dir = temporal()?;
    let root = dir.path();
    pass(
        root,
        "first.slang",
        r#"
#if !defined(_HAS_ORIGINALASPECT_UNIFORMS) || !defined(_HAS_FRAMETIME_UNIFORMS)
#error missing frontend feature
#endif
void main(){color=texture(Source,uv);}"#,
    )?;
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    renderer.set_shader_preset(&root.join("first.slang"))?;
    renderer.set_shader_preset(&root.join("base.slangp"))?;
    Ok(())
}

#[test]
fn duplicate_effective_aliases_are_rejected() -> Result<()> {
    let dir = temporal()?;
    let path = dir.path().join("duplicate.slangp");
    let mut renderer = noop_renderer(wgpu::TextureFormat::Rgba8Unorm)?;
    for name in ["Bloom", "BloomFeedback"] {
        write(
            &path,
            format!(
                "shaders=2\nshader0=first.slang\nshader1=first.slang\nalias0=Bloom\nalias1={name}\n"
            ),
        )?;
        assert!(
            renderer.set_shader_preset(&path).is_err(),
            "accepted {name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn alias_replaces_shader_name_instead_of_shadowing_another_pass() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temporal()?;
    let root = dir.path();
    pass(root, "red.slang", "void main(){color=vec4(1,0,0,1);}")?;
    write(
        root.join("blue.slang"),
        "#version 450\n#pragma name Bloom\n#include \"common.inc\"\nvoid main(){color=vec4(0,0,1,1);}\n",
    )?;
    pass(
        root,
        "show.slang",
        r#"layout(set=0,binding=3) uniform sampler2D Bloom;
layout(set=0,binding=4) uniform sampler2D Blur;
void main(){ color=vec4(texture(Bloom,uv).r,texture(Blur,uv).b,0,1); }"#,
    )?;
    write(
        root.join("alias.slangp"),
        "shaders=3\nshader0=red.slang\nalias0=Bloom\nshader1=blue.slang\nalias1=Blur\nshader2=show.slang\n",
    )?;
    let mut renderer = gpu_renderer()?;
    renderer.set_shader_preset(&root.join("alias.slangp"))?;
    renderer.upload((2, 2, &BLACK.repeat(4)))?;
    assert_eq!(pixel(&mut renderer, (2, 2), SQUARE)?, [255, 255, 0, 255]);
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn previous_images_keep_their_sizes_until_recycled() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temporal()?;
    let root = dir.path();
    pass(
        root,
        "first.slang",
        "void main(){color=texture(Source,uv);}",
    )?;
    pass(
        root,
        "next.slang",
        r#"layout(push_constant) uniform Push {vec4 OriginalHistorySize1; vec4 PassFeedbackSize0;} sizes;
layout(set=0,binding=3) uniform sampler2D OriginalHistory1;
layout(set=0,binding=4) uniform sampler2D PassFeedback0;
void main(){color=vec4(texture(OriginalHistory1,uv).r,texture(PassFeedback0,uv).r,sizes.OriginalHistorySize1.x/8.,sizes.PassFeedbackSize0.x/8.);}"#,
    )?;
    write(
        root.join("mixed.slangp"),
        "shaders=2\nshader0=first.slang\nscale_type0=viewport\nscale0=1.0\nshader1=next.slang\n",
    )?;
    let mut renderer = gpu_renderer()?;
    renderer.set_shader_preset(&root.join("mixed.slangp"))?;
    renderer.upload((2, 2, &RED.repeat(4)))?;
    draw(&mut renderer, (4, 4))?;
    renderer.upload((4, 4, &BLACK.repeat(16)))?;
    let expected = [255, 255, 64, 128];
    assert_eq!(pixel(&mut renderer, (6, 6), SQUARE)?, expected);
    assert_eq!(pixel(&mut renderer, (8, 8), SQUARE)?, expected);
    renderer.upload((4, 4, &RED.repeat(16)))?;
    assert_eq!(pixel(&mut renderer, (8, 8), SQUARE)?, [0, 0, 128, 255]);
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn aspect_and_final_viewport_follow_display_geometry() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temporal()?;
    let root = dir.path();
    pass(
        root,
        "view.slang",
        r#"layout(push_constant) uniform Push {vec4 OutputSize; vec4 FinalViewportSize; float OriginalAspect; float OriginalAspectRotated;} p;
void main(){color=vec4(p.OutputSize.x/8.,p.FinalViewportSize.x/8.,p.OriginalAspect/2.,p.OriginalAspectRotated/2.);}"#,
    )?;
    let mut renderer = gpu_renderer()?;
    renderer.set_shader_preset(&root.join("view.slang"))?;
    renderer.upload((2, 2, &BLACK.repeat(4)))?;
    for n in [1, 2, 3, 0] {
        renderer.rotation = crate::Rotation::new(n);
        let odd = n % 2 == 1;
        let size = if odd { (2, 4) } else { (4, 2) };
        assert_eq!(
            pixel(
                &mut renderer,
                size,
                Geometry {
                    width: 4,
                    height: 2,
                    aspect_ratio: None
                }
            )?,
            if odd {
                [128, 64, 255, 64]
            } else {
                [128, 128, 255, 255]
            }
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn fractional_mip_filter_depends_on_next_pass() -> Result<()> {
    let _guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temporal()?;
    let root = dir.path();
    pass(
        root,
        "first.slang",
        "void main(){color=texture(Source,uv);}",
    )?;
    pass(
        root,
        "lod.slang",
        "void main(){color=textureLod(Source,vec2(0.25),0.25);}",
    )?;
    let mut renderer = gpu_renderer()?;
    for (passes, tail, red) in [
        (2, "", 255u8),
        (3, "shader2=first.slang\nmipmap_input2=true\n", 223),
    ] {
        write(
            root.join("mip.slangp"),
            format!(
                "shaders={passes}\nshader0=first.slang\nshader1=lod.slang\nmipmap_input1=true\nfilter_linear1=true\nwrap_mode1=clamp_to_edge\n{tail}"
            ),
        )?;
        renderer.set_shader_preset(&root.join("mip.slangp"))?;
        renderer.upload((2, 2, [RED, BLACK, RED, BLACK].as_flattened()))?;
        let actual = pixel(&mut renderer, (2, 2), SQUARE)?[0];
        assert!(
            actual.abs_diff(red) <= 1,
            "{passes} passes: expected {red}, got {actual}"
        );
    }
    Ok(())
}
