use super::*;
use glow::HasContext;
use retroflux_libretro_sys::retro_hw_render_callback;

#[test]
#[ignore = "requires a matching Vulkan and GL device with external FD support"]
fn gl_mailbox_preserves_leases_and_orientation_across_resizes() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    let output = Output::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
    // SAFETY: Only integers, bools and nullable function pointers.
    let mut request: retro_hw_render_callback = unsafe { std::mem::zeroed() };
    unsafe extern "C" fn reset() {}
    request.context_reset = Some(reset);
    request.bottom_left_origin = true;
    let mut hw = Hardware::Gl(Box::new(Gl::create(request).unwrap()));
    let _ = hw.prepare(640, 480, Default::default()).unwrap();
    // The framebuffer name handed to the core must remain stable until teardown.
    let original = hw.framebuffer();
    assert!(hw.prepare(128, 128, Default::default()).is_err());
    assert_eq!(hw.framebuffer(), original);
    hw.connect(output).unwrap();
    let _current = hw.bind().unwrap();
    let mut first = None;
    for (i, width) in [1, 1, 1, 1, 4, 3, 640, 637].into_iter().enumerate() {
        let Hardware::Gl(ctx) = &hw else {
            unreachable!()
        };
        let height = if width > 4 { 480 } else { 2 };
        let gl = &ctx.target.as_ref().unwrap().gl;
        // SAFETY: The offscreen target is bound to the current GL context.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.clear_color(0., 0., 1., 0.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(0, 1, width as i32 / 2 + 1, height as i32 - 1);
            gl.clear_color(1., i as f32 / 255., 0., 1.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            if i == 2 {
                gl.read_buffer(glow::NONE);
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            }
            // A core may leave a stale GL error pending at refresh.
            gl.enable(u32::MAX);
        }
        let frame = hw.render(width, height).unwrap().unwrap();
        if i == 2 {
            let Hardware::Gl(ctx) = &hw else {
                unreachable!()
            };
            let target = ctx.target.as_ref().unwrap();
            let gl = &target.gl;
            // SAFETY: The core context is current and still owns this FBO.
            unsafe {
                assert_eq!(
                    gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                    None
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
                assert_eq!(gl.get_parameter_i32(glow::READ_BUFFER), glow::NONE as i32);
                gl.read_buffer(glow::COLOR_ATTACHMENT0);
            }
        }
        if i == 0 {
            first = Some(frame);
            continue;
        }
        for (index, pixel) in frame
            .pixels()
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            let (x, y) = (index as u32 % width, index as u32 / width);
            let expected = if y < height - 1 && x <= width / 2 {
                [255, i as u8, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            assert_eq!(*pixel, expected, "{width}x{height} pixel {x},{y}");
        }
    }
    let Hardware::Gl(ctx) = &hw else {
        unreachable!()
    };
    let target = ctx.target.as_ref().unwrap();
    // SAFETY: Deliberately make the current read framebuffer incomplete.
    unsafe {
        target.gl.framebuffer_renderbuffer(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::RENDERBUFFER,
            None,
        );
    }
    assert!(hw.read(1, 1, &mut Vec::new()).is_err());
    drop(_current);
    drop(hw);
    assert_eq!(
        first.unwrap().pixels().unwrap(),
        [255, 0, 0, 255, 0, 0, 255, 255]
    );
}
