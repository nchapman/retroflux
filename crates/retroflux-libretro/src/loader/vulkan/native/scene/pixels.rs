use super::*;
use crate::loader::vulkan::native::REDRAW;
use crate::loader::vulkan::{Negotiation, Session, Vulkan, bench};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const ORANGE: [u8; 4] = [255, 128, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn menu() -> Arc<NativeOverlay> {
    // The right two columns are stale after a resize. They must be clipped,
    // not squeezed into the two remaining columns. Row zero covers a bar.
    let pixels = [
        [128, 0, 0, 128],
        BLUE,
        ORANGE,
        ORANGE,
        [0, 128, 0, 128],
        BLUE,
        ORANGE,
        ORANGE,
    ];
    Arc::new(NativeOverlay::new((2, 0, 4, 2), pixels.as_flattened().to_vec()).unwrap())
}

// Stand in for WSI with a readable color attachment. Neither recording nor
// reading this paused presentation may require a libretro refresh.
fn redraw(
    session: &Session,
    scene: &mut Scene,
    composition: &NativeComposition,
    width: u32,
) -> Vec<[u8; 4]> {
    redraw_in(session, scene, composition, width, 0, inset(width))
}

fn inset(width: u32) -> vk::Rect2D {
    vk::Rect2D {
        offset: vk::Offset2D { x: 1, y: 1 },
        extent: vk::Extent2D {
            width: width - 2,
            height: 4,
        },
    }
}

fn redraw_in(
    session: &Session,
    scene: &mut Scene,
    composition: &NativeComposition,
    width: u32,
    turns: u32,
    viewport: vk::Rect2D,
) -> Vec<[u8; 4]> {
    let ctx = &session.context;
    let before = session.shared.index();
    let layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
    let overlay = Pipeline::overlay(&ctx.device, RGBA, layout).unwrap();
    let extent = vk::Extent2D { width, height: 6 };
    let image = Texture::new(ctx, extent, Some(overlay.render_pass())).unwrap();
    let output = Output {
        rotation: retroflux_video::Rotation::new(turns),
        overlay: &overlay,
        format: RGBA,
        layout,
        framebuffer: image.framebuffer,
        extent,
        viewport,
    };
    let mut upload = None;
    let mut commands = Readback::new(ctx).unwrap();
    let cmd = commands.begin().unwrap();
    // SAFETY: Compatible, live offscreen framebuffer. The synchronous submit
    // retires every object before it can leave this helper.
    unsafe {
        scene
            .compose(ctx, cmd, REDRAW, &mut upload, composition, output)
            .unwrap();
        ctx.device.end_command_buffer(cmd).unwrap();
    }
    let mut frame = Frame::default();
    frame.commands.push(cmd);
    commands.submit(ctx, &session.shared, frame).unwrap();
    let displayed = Scene {
        retained: Some(Rc::new(image)),
        ..Default::default()
    };
    let (_, _, bytes) = displayed
        .capture(ctx, &session.shared, &mut commands)
        .unwrap()
        .unwrap();
    assert_eq!(session.shared.index(), before);
    bytes.as_chunks::<4>().0.to_vec()
}

#[test]
#[ignore = "requires a Vulkan device; serialize with flock /tmp/retroflux-gpu.lock"]
fn paused_menu_clears_black_then_clips_and_blends_without_a_core_frame() {
    let mut backend = Vulkan::new().unwrap();
    backend.prepare(Negotiation::default()).unwrap();
    let session = backend.active.as_ref().unwrap();
    let mut scene = Scene::default();
    let ui = NativeComposition {
        overlay: Some(menu()),
        ..Default::default()
    };
    let pixels = redraw(session, &mut scene, &ui, 4);
    assert_eq!(
        &pixels[..8],
        &[
            BLACK,
            BLACK,
            [128, 0, 0, 255],
            BLUE,
            BLACK,
            BLACK,
            [0, 128, 0, 255],
            BLUE
        ]
    );
    assert!(
        scene
            .capture(
                &session.context,
                &session.shared,
                &mut session.readback.borrow_mut()
            )
            .unwrap()
            .is_none()
    );
    let replacement = NativeComposition {
        overlay: Some(Arc::new(
            NativeOverlay::new((0, 5, 4, 2), [ORANGE; 8].as_flattened().to_vec()).unwrap(),
        )),
        ..Default::default()
    };
    let updated = redraw(session, &mut scene, &replacement, 4);
    assert_eq!(&updated[..20], &[BLACK; 20]);
    assert_eq!(&updated[20..], &[ORANGE; 4]);
    let cleared = redraw(session, &mut scene, &NativeComposition::default(), 4);
    assert_eq!(cleared, [BLACK; 24]);
}

#[test]
#[ignore = "requires a Vulkan device; serialize with flock /tmp/retroflux-gpu.lock"]
fn retained_active_frame_survives_core_teardown_resize_multipass_and_overlay() {
    let mut backend = Vulkan::new().unwrap();
    backend.prepare(Negotiation::default()).unwrap();
    let session = backend.active.as_ref().unwrap();
    let ctx = &session.context;
    let mut scene = Scene::default();
    let normalize = Pipeline::normalize(&ctx.device).unwrap();
    let mut commands = Readback::new(ctx).unwrap();
    bench::with_image(&backend, 4, 6, RGBA, vk::ImageUsageFlags::empty(), |_| {
        session
            .shared
            .refresh(false, |mut frame| {
                let cmd = commands.begin()?;
                let fresh = Fresh {
                    extent: vk::Extent2D {
                        width: 1,
                        height: 4,
                    },
                    flip: true,
                };
                // SAFETY: The fixture supplies a sampleable view and producer
                // commands. Submit normalization with them before fixture teardown.
                unsafe {
                    scene.normalize(ctx, cmd, 0, &normalize, frame.source.unwrap(), fresh)?;
                    ctx.device.end_command_buffer(cmd).unwrap();
                }
                frame.commands.push(cmd);
                commands.submit(ctx, &session.shared, frame)
            })
            .unwrap();
    });
    let expected = (1, 4, [BLUE, ORANGE, ORANGE, ORANGE].as_flattened().to_vec());
    assert_eq!(
        scene
            .capture(ctx, &session.shared, &mut commands)
            .unwrap()
            .unwrap(),
        expected
    );
    let plain = redraw(session, &mut scene, &NativeComposition::default(), 4);
    assert_eq!(
        &plain[4..12],
        &[BLACK, BLUE, BLUE, BLACK, BLACK, ORANGE, ORANGE, BLACK]
    );
    for turns in 0..4 {
        let pixels = redraw_in(
            session,
            &mut scene,
            &NativeComposition::default(),
            6,
            turns,
            inset(6),
        );
        for y in 0..4 {
            for x in 0..4 {
                let blue = [y == 0, x == 0, y == 3, x == 3][turns as usize];
                assert_eq!(
                    pixels[(y + 1) * 6 + x + 1],
                    if blue { BLUE } else { ORANGE }
                );
            }
        }
    }
    // The first source row covers the three rows above the drawable.
    // Clamping the viewport instead of clipping would leave a blue stripe.
    let cropped = vk::Rect2D {
        offset: vk::Offset2D { x: -1, y: -3 },
        extent: vk::Extent2D {
            width: 6,
            height: 12,
        },
    };
    let pixels = redraw_in(
        session,
        &mut scene,
        &NativeComposition::default(),
        4,
        0,
        cropped,
    );
    assert_eq!(pixels, [ORANGE; 24]);
    // Detect sampling the oversized fixture or running passes out of order.
    let effects = [
        "fn effect(uv: vec2f) -> vec4f {
             let exact = all(textureDimensions(pixels) == vec2u(1,4));
             return select(vec4f(0.), nearest(uv).bgra, exact);
         }",
        "fn effect(uv: vec2f) -> vec4f {
             return vec4f(nearest(uv).rg, f32(textureDimensions(pixels).x)/255., 1.);
         }",
        NEAREST,
        "fn effect(uv: vec2f) -> vec4f { return nearest(uv).rbga; }",
    ];
    let ui = NativeComposition {
        overlay: Some(menu()),
        effects: effects.map(String::from).into(),
    };
    let pixels = redraw(session, &mut scene, &ui, 4);
    assert_eq!(
        &pixels[..8],
        &[
            BLACK,
            BLACK,
            [128, 0, 0, 255],
            BLUE,
            BLACK,
            [255, 2, 0, 255],
            [127, 129, 0, 255],
            BLUE
        ]
    );
    assert_eq!(pixels[9], [0, 2, 128, 255]);
    assert_eq!(redraw(session, &mut scene, &ui, 4), pixels);
    let resized = redraw(session, &mut scene, &ui, 6);
    assert_eq!(resized[7], [255, 4, 0, 255]);
    assert_eq!(resized[10], ORANGE);
    assert_eq!(
        scene
            .capture(ctx, &session.shared, &mut commands)
            .unwrap()
            .unwrap(),
        expected
    );
    // Reject the entire replacement, including its valid first pass, while
    // recording this same paused redraw. Neither stale filtering nor lost UI.
    let rejected = NativeComposition {
        effects: Arc::from([effects[0].into(), "not WGSL".into()]),
        overlay: Some(menu()),
    };
    let fallback = redraw(session, &mut scene, &rejected, 4);
    assert_eq!(fallback[5], BLUE);
    assert_eq!(fallback[6], [0, 128, 127, 255]);
    assert_eq!(fallback[9], ORANGE);
    scene.invalidate_frame();
    let paused = redraw(session, &mut scene, &ui, 6);
    assert_eq!(paused[7], BLACK);
    assert_eq!(paused[8], [0, 128, 0, 255]);
    assert!(
        scene
            .capture(ctx, &session.shared, &mut commands)
            .unwrap()
            .is_none()
    );
    assert_eq!(session.shared.index(), 1);
}
