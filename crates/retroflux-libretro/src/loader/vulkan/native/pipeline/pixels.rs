use super::*;
use crate::loader::vulkan::{Negotiation, Readback, Vulkan, abi::Image, bench};

#[test]
#[ignore = "requires a Vulkan device; serialize with flock /tmp/retroflux-gpu.lock"]
fn draw_active_rows_through_srgb_swizzle_to_unorm() {
    let mut backend = Vulkan::new().unwrap();
    backend.prepare(Negotiation::default()).unwrap();
    let session = backend.active.as_ref().unwrap();
    let device = &session.context.device;
    let api = &session.interface;
    let format = vk::Format::R8G8B8A8_UNORM;
    let layout = vk::ImageLayout::GENERAL;
    let pipeline = Pipeline::new(device, format, layout, Shader::Normalize).unwrap();
    let commands = Readback::new(&session.context).unwrap();
    bench::with_image(
        &backend,
        4,
        6,
        format,
        vk::ImageUsageFlags::COLOR_ATTACHMENT,
        |fixture| {
            // Finish the producer, then reuse its scratch layer as our output.
            let mut bytes = Vec::new();
            backend.read(4, 6, &mut bytes).unwrap();
            let info = fixture.info.format(vk::Format::R8G8B8A8_SRGB).components(
                vk::ComponentMapping::default()
                    .r(vk::ComponentSwizzle::B)
                    .b(vk::ComponentSwizzle::R),
            );
            let target_info = fixture
                .info
                .subresource_range(info.subresource_range.base_array_layer(1));
            let extent = vk::Extent2D {
                width: 4,
                height: 6,
            };
            let area = vk::Rect2D::default()
                .offset(vk::Offset2D { x: 1, y: 1 })
                .extent(vk::Extent2D {
                    width: 2,
                    height: 4,
                });
            // SAFETY: A mutable 2-layer image with disjoint view ranges. All uses
            // complete in synchronous read() on the same device before cleanup.
            unsafe {
                let source = Source {
                    view: device.create_image_view(&info, None).unwrap(),
                    view_type: info.view_type,
                    image: info.image,
                    layout: fixture.layout,
                    format: info.format,
                    components: info.components,
                    range: info.subresource_range,
                    family: api.family,
                };
                let target = Image {
                    view: device.create_image_view(&target_info, None).unwrap(),
                    info: target_info,
                    layout,
                };
                let attachments = [target.view];
                let fb = vk::FramebufferCreateInfo::default()
                    .render_pass(pipeline.render_pass())
                    .attachments(&attachments)
                    .width(4)
                    .height(6)
                    .layers(1);
                let framebuffer = device.create_framebuffer(&fb, None).unwrap();
                for flip in [false, true] {
                    let cmd = commands.begin().unwrap();
                    pipeline.begin(cmd, framebuffer, extent);
                    pipeline.draw(
                        cmd,
                        0,
                        area,
                        &source,
                        [
                            1,
                            4,
                            u32::from(flip),
                            encode_mask(source.format, source.components),
                        ],
                        Default::default(),
                    );
                    device.cmd_end_render_pass(cmd);
                    device.end_command_buffer(cmd).unwrap();
                    (api.set_command_buffers)(api.handle, 1, &cmd);
                    (api.set_image)(api.handle, &target, 0, std::ptr::null(), api.family);
                    backend.read(4, 6, &mut bytes).unwrap();
                    for (i, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
                        let (x, y) = (i % 4, i / 4);
                        let expected: u32 = if !(1..3).contains(&x) || !(1..5).contains(&y) {
                            0xff000000
                        } else if y == if flip { 1 } else { 4 } {
                            0xffff0000
                        } else {
                            0xff0080ff
                        };
                        assert_eq!(*pixel, expected.to_ne_bytes(), "({x},{y}), flip={flip}");
                    }
                }
                device.destroy_framebuffer(framebuffer, None);
                device.destroy_image_view(target.view, None);
                device.destroy_image_view(source.view, None);
            }
        },
    );
}
