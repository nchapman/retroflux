use super::*;

#[test]
#[ignore = "requires a GPU; run mise run video:check"]
fn captured_bgra_lease_returns_opaque_rgba_bytes() {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default())).unwrap();
    let (device, queue) = open_device(&adapter, &Default::default()).unwrap();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        texture.as_image_copy(),
        &[1, 128, 255, 0, 64, 0, 5, 100],
        Default::default(),
        texture.size(),
    );
    let frame = Frame {
        texture: Arc::new(texture),
        device,
        queue,
        capture: Arc::default(),
    };
    assert_eq!(frame.pixels().unwrap(), [255, 128, 1, 255, 5, 0, 64, 255]);
}

#[test]
fn odd_width_capture_has_exact_length_opaque_alpha_and_shared_storage() {
    // The noop backend validates copy layout and implements buffer mapping,
    // not texture contents. Check the capture contract, not rendered colors.
    let (device, queue) = wgpu::Device::noop(&Default::default());
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 65,
            height: 3,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let frame = Frame {
        texture: Arc::new(texture),
        device,
        queue,
        capture: Arc::default(),
    };
    let lease = frame.clone();
    let pixels = frame.pixels().unwrap();
    assert_eq!(pixels.len(), 65 * 3 * 4);
    assert!(pixels.as_chunks::<4>().0.iter().all(|rgba| rgba[3] == 255));
    assert!(std::ptr::eq(pixels, lease.pixels().unwrap()));
}
