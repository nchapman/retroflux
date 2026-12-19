use super::*;
use crate::presenter::tests::{INVERT, RED, SWAP, draw, noop_renderer};

fn bindings(stage: &Stage, size: (u32, u32)) -> Vec<wgpu::BindGroup> {
    assert_eq!(stage.targets.len(), 2);
    assert_ne!(stage.targets[0].binding, stage.targets[1].binding);
    stage
        .targets
        .iter()
        .map(|image| {
            assert_eq!(image.size(), size);
            assert_eq!(
                image.view.texture().format(),
                wgpu::TextureFormat::Rgba8UnormSrgb
            );
            image.binding.clone()
        })
        .collect()
}

#[test]
fn repeats_reuse_ping_pong_targets_and_resize_only_the_affected_stage() -> Result<()> {
    let mut renderer = noop_renderer(wgpu::TextureFormat::Bgra8UnormSrgb)?;
    renderer.set_shader_passes(&[SWAP, SWAP, SWAP, INVERT, INVERT, INVERT])?;
    renderer.upload((2, 2, [RED; 4].as_flattened()))?;
    draw(&mut renderer, (8, 6))?;
    let chain = &renderer.shaders;
    assert_eq!(chain.source.pipelines.len(), 3);
    assert_eq!(chain.viewport.pipelines.len(), 2);
    let output = chain.output.clone().unwrap();
    let source = bindings(&chain.source, (2, 2));
    let viewport = bindings(&chain.viewport, (6, 6));

    // Changing just the letterbox must not invalidate either stage.
    draw(&mut renderer, (10, 6))?;
    assert_eq!(bindings(&renderer.shaders.source, (2, 2)), source);
    assert_eq!(bindings(&renderer.shaders.viewport, (6, 6)), viewport);
    draw(&mut renderer, (10, 8))?;
    assert_eq!(bindings(&renderer.shaders.source, (2, 2)), source);
    let resized = bindings(&renderer.shaders.viewport, (8, 8));
    assert_ne!(resized, viewport);
    renderer.upload((1, 1, &RED))?;
    draw(&mut renderer, (10, 8))?;
    assert_ne!(bindings(&renderer.shaders.source, (1, 1)), source);
    assert_eq!(bindings(&renderer.shaders.viewport, (8, 8)), resized);

    renderer.shaders.clear_targets();
    assert!(renderer.shaders.source.targets.is_empty());
    assert!(renderer.shaders.viewport.targets.is_empty());
    draw(&mut renderer, (10, 8))?;
    assert_ne!(bindings(&renderer.shaders.viewport, (8, 8)), resized);
    assert_eq!(renderer.shaders.output.as_ref(), Some(&output));
    Ok(())
}

#[test]
fn shader_replacement_is_atomic_even_when_a_later_pass_fails() -> Result<()> {
    let mut renderer = noop_renderer(wgpu::TextureFormat::Bgra8Unorm)?;
    renderer.upload((1, 1, &RED))?;
    renderer.set_shader_passes(&[SWAP, INVERT])?;
    draw(&mut renderer, (6, 4))?;
    let source = renderer.shaders.source.targets[0].binding.clone();
    let output = renderer.shaders.output.clone().unwrap();
    assert!(renderer.shaders.viewport.targets.is_empty());
    for wgsl in [
        "not WGSL",
        "@group(0) @binding(1) var<uniform> extra: vec4f;
         fn effect(uv: vec2f) -> vec4f { return extra; }",
    ] {
        let error = renderer
            .set_shader_passes(&[SWAP, ShaderPass { wgsl, ..INVERT }])
            .unwrap_err();
        assert!(error.to_string().starts_with("shader pass 2:"), "{error}");
    }
    let error = renderer.set_shader_passes(&[INVERT, SWAP]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "source passes must precede viewport passes"
    );
    draw(&mut renderer, (6, 4))?;
    assert_eq!(renderer.shaders.source.targets[0].binding, source);
    assert_eq!(renderer.shaders.output.as_ref(), Some(&output));
    renderer.set_shader_passes(&[])?;
    draw(&mut renderer, (6, 4))?;
    assert!(renderer.shaders.output.is_none());
    assert!(renderer.shaders.source.targets.is_empty());
    assert!(renderer.shaders.viewport.targets.is_empty());
    Ok(())
}
