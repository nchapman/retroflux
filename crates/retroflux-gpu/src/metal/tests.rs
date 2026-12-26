use std::sync::mpsc;

use super::*;
use wgpu::TextureFormat::{self, Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};

// Substitute only the imported texture. Noop validates the copy and services
// submission callbacks, but does not emulate the mailbox's pixel contents.
fn mailbox(format: TextureFormat, destination: TextureFormat) -> MetalSource {
    let (device, queue) = wgpu::Device::noop(&Default::default());
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 65,
            height: 3,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    MetalSource {
        output: Output::new(device, queue, destination).unwrap(),
        source,
        pool: Vec::new(),
        last: None,
    }
}

fn completion(mailbox: &MetalSource) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::channel();
    mailbox.output.queue.on_submitted_work_done(move || {
        let _ = tx.send(());
    });
    rx
}

#[test]
fn copy_target_format_combines_source_channel_layout_with_destination_encoding() {
    for (format, destination, expected) in [
        (Rgba8Unorm, Rgba8Unorm, Rgba8Unorm),
        (Bgra8Unorm, Rgba8Unorm, Bgra8Unorm),
        (Rgba8Unorm, Rgba8UnormSrgb, Rgba8UnormSrgb),
        (Bgra8Unorm, Rgba8UnormSrgb, Bgra8UnormSrgb),
    ] {
        let mut mailbox = mailbox(format, destination);
        let frame = mailbox.receive().unwrap();
        assert_eq!(frame.texture.size(), mailbox.source.size());
        assert_eq!(frame.texture.format(), expected);
        assert!(
            frame
                .texture
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        );
        assert!(mailbox.last.is_some());
        let rx = completion(&mailbox);
        drop(mailbox);
        rx.try_recv().unwrap();
        assert_eq!(frame.pixels().unwrap().len(), 65 * 3 * 4);
    }
}

#[test]
fn held_leases_block_production_until_the_last_clone_releases_a_slot() {
    let mut mailbox = mailbox(Bgra8Unorm, Rgba8UnormSrgb);
    let first = mailbox.receive().unwrap();
    first.pixels().unwrap();
    let mut held = vec![first];
    for _ in 1..MAX_FRAMES {
        mailbox.prepare().unwrap();
        assert!(mailbox.last.is_none());
        let frame = mailbox.receive().unwrap();
        assert!(
            held.iter()
                .all(|other| !Arc::ptr_eq(&other.texture, &frame.texture))
        );
        held.push(frame);
    }
    let first = held.remove(0);
    let lease = first.clone();
    let slot = Arc::downgrade(&first.texture);
    drop(first);
    let rx = completion(&mailbox);
    assert_eq!(mailbox.prepare(), Err("all hardware frame slots held"));
    assert_eq!(
        mailbox.receive().err().as_deref(),
        Some("all hardware frame slots held")
    );
    assert!(mailbox.last.is_some());
    assert_eq!(mailbox.pool.len(), MAX_FRAMES);

    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    drop(lease);
    mailbox.prepare().unwrap();
    assert!(mailbox.last.is_none());
    rx.try_recv().unwrap();
    let next = mailbox.receive().unwrap();
    assert!(Arc::ptr_eq(&next.texture, &slot.upgrade().unwrap()));
    assert!(next.capture.get().is_none());
    assert_eq!(mailbox.pool.len(), MAX_FRAMES);
    assert!(mailbox.last.is_some());
}
