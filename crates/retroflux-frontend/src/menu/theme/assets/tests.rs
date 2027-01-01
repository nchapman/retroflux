use super::*;
use raster::{MAX_FILE, MAX_SIDE};
use std::fs;
use std::time::{Duration, Instant};

#[cfg(feature = "gles")]
#[test]
fn theme_art_fits_the_handheld_atlas_after_driver_switches() {
    let size = Size::new([1024, 1024], 1024., 1024.);
    assert_eq!([size.width, size.height], [512, 512]);
}

fn request(path: &Path) -> Request {
    Request {
        source: Source::Theme(path.to_owned().into()),
        raster: Raster::new([0, 0], u32::MAX, false),
    }
}

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&[255, 0, 0, 255, 0, 0, 255, 0])
        .unwrap();
    bytes
}

fn finish(assets: &mut Assets) -> bool {
    assets.publish_demand();
    let timeout = Instant::now() + Duration::from_secs(5);
    let mut redraw = false;
    while assets.pending() {
        assert!(Instant::now() < timeout);
        redraw |= assets.update();
        thread::yield_now();
    }
    redraw
}

#[test]
fn target_infers_missing_axes_and_limits_large_images_proportionally() {
    for (target, expected) in [
        ([0, 0], [RASTER_LIMIT, RASTER_LIMIT / 4]),
        ([80, 0], [80, 20]),
        ([0, 80], [320, 80]),
        ([40, 40], [40, 40]),
        ([u32::MAX, 1], [RASTER_LIMIT, 1]),
    ] {
        let size = Size::new(target, 1024.0, 256.0);
        assert_eq!([size.width, size.height], expected);
        assert_eq!(size.aspect, 4.0);
    }
}

#[test]
fn png_interpolation_does_not_bleed_transparent_rgb() {
    let mut r = request(Path::new("test"));
    r.raster.target = [3, 1];
    let (_, smooth) = r.decode(&png()).unwrap();
    assert_eq!(&smooth[4..7], &[255, 0, 0]);
    assert!((126..=129).contains(&smooth[7]));
    r.raster.nearest = true;
    let (_, sharp) = r.decode(&png()).unwrap();
    assert_eq!(&sharp[4..8], &[0, 0, 255, 0]);
}

#[test]
fn shrinking_a_diagonal_preserves_partial_coverage_without_transparent_color() {
    // Each 4x4 footprint contains one opaque diagonal and twelve transparent pixels.
    let source = (0..8)
        .flat_map(|y| {
            (0..8).flat_map(move |x| {
                if (x + y) % 4 == 1 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 0]
                }
            })
        })
        .collect::<Vec<_>>();
    let size = Size::new([2, 2], 8., 8.);
    let smooth = size.resize(8, 8, source.clone(), false).unwrap();
    assert_eq!(smooth, [255, 0, 0, 64].repeat(4));
    assert_eq!(
        size.resize(8, 8, source, true).unwrap(),
        [0, 0, 255, 0].repeat(4)
    );
}

#[test]
fn reduced_odd_artwork_keeps_the_outer_edges() {
    let mut source = [0, 0, 0, 255].repeat(9 * 9);
    source[4 * 80] = 255;
    let result = Size::new([4, 4], 9., 9.)
        .resize(9, 9, source, false)
        .unwrap();
    assert_eq!(result.len(), 4 * 4 * 4);
    assert!(result[4 * 15] > 0);
    assert_eq!(result[..4 * 15], [0, 0, 0, 255].repeat(15));
}

#[test]
fn jpeg_thumbnail_preserves_original_aspect_and_opaque_alpha() {
    // Two constant grayscale blocks: unit quantization, one-bit DC and EOB codes.
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    bytes.extend([1; 64]);
    bytes.extend([0xff, 0xc0, 0, 11, 8, 0, 8, 0, 16, 1, 1, 0x11, 0]);
    for id in [0, 0x10] {
        bytes.extend([0xff, 0xc4, 0, 20, id, 1]);
        bytes.extend([0; 16]);
    }
    bytes.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 15, 0xff, 0xd9]);
    let mut r = request(Path::new("test"));
    r.raster.target = [2, 1];
    assert!(r.decode(&bytes[..bytes.len() - 2]).is_none());
    let (size, pixels) = r.decode(&bytes).unwrap();
    assert_eq!(size.aspect, 2.0);
    assert_eq!(pixels, [128, 128, 128, 255].repeat(2));
}

#[test]
fn svg_is_straight_tinted_and_does_not_load_external_images() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("icon.svg");
    let other = root.path().join("other.svg");
    fs::write(&other, r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#).unwrap();
    fs::write(
        &path,
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 1">
        <rect width="1" height="1" fill="white" opacity="0.5"/>
        <image href="{}" x="1" width="1" height="1"/></svg>"#,
            other.display()
        ),
    )
    .unwrap();
    let mut r = request(&path);
    r.raster.target = [0, 4];
    r.raster.tint = 0x8040ff80;
    let Asset::Image(b) = r.load().unwrap() else {
        panic!()
    };
    assert_eq!((b.width, b.height, b.aspect), (8, 4, 2.0));
    assert_eq!(&b.pixels[..4], &[128, 64, 255, 64]);
    assert_eq!(&b.pixels[24..28], &[0; 4]);
}

#[test]
fn solid_panel_keeps_a_single_texel_and_contain_only_allocates_visible_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("panel.svg");
    fs::write(&file, r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="1"><rect width="4" height="1" fill="white"/></svg>"#).unwrap();
    let mut assets = Assets::default();
    let mut spec = Raster::new([400, 400], 0x123456ff, false);
    spec.contain = true;
    assets.request(&file, spec);
    assert!(finish(&mut assets));
    let panel = assets.request(&file, spec).unwrap();
    assert_eq!(panel.aspect, 4.);
    assert_eq!(&*panel.pixels, &[0x12, 0x34, 0x56, 0xff]);
    assert_eq!((panel.width, panel.height), (1, 1));
    let mut r = request(&file);
    r.raster.target = [400, 400];
    r.raster.contain = true;
    let size = r.size(4., 1.);
    assert_eq!((size.width, size.height), (400, 100));
}

#[test]
fn rejects_oversized_and_corrupt_input() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("large");
    let r = request(&path);
    fs::File::create(&path)
        .unwrap()
        .set_len(MAX_FILE + 1)
        .unwrap();
    assert!(r.load().is_none());
    let mut header = Vec::new();
    png::Encoder::new(&mut header, MAX_SIDE, MAX_SIDE)
        .write_header()
        .unwrap();
    assert!(r.decode(&header).is_none());
    assert!(r.decode(&png()[..40]).is_none());
    assert!(r.decode(&[0xff, 0xd8, 0]).is_none());
    assert!(r.svg(b"<svg>").is_none());
}

#[test]
fn frame_replaces_backlog_and_hits_share_storage_even_after_removal() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a.png");
    fs::write(&path, png()).unwrap();
    let mut assets = Assets::default();
    assets.begin_frame();
    for width in 1..=200 {
        assets.get(&path, [width, 0], u32::MAX, false);
    }
    assert_eq!(assets.waiting.len(), MAX_WAITING);
    assets.publish_demand();
    assets.begin_frame();
    for _ in 0..3 {
        assert!(assets.get(&path, [0, 0], u32::MAX, false).is_none());
    }
    assert_eq!(assets.waiting.len(), 1);
    assert!(finish(&mut assets));
    assert_eq!(assets.cache.len(), 1);
    let b = assets.get(&path, [0, 0], u32::MAX, false).unwrap();
    fs::remove_file(&path).unwrap();
    assets.begin_frame();
    let hit = assets.get(&path, [0, 0], u32::MAX, false).unwrap();
    assert!(Arc::ptr_eq(&b.pixels, &hit.pixels));
    assert!(!assets.pending());
    assert!(assets.get(&path, [0, 0], 0, false).is_none());
    assert!(!finish(&mut assets));
    assert!(assets.get(&path, [0, 0], 0, false).is_none());
    assert!(!assets.pending());
}

#[test]
fn a_full_queue_admits_focused_media_and_skips_stale_decodes() {
    use retroflux_library::{Game, System};
    let dir = tempfile::tempdir().unwrap();
    let system = System::new(dir.path().join("roms/gb"), dir.path().join("ES-DE"));
    let game = Game::new(system.root.join("selected.gb"), Arc::new(system));
    let (requests, rx) = mpsc::sync_channel(PIPELINE);
    let (tx, results) = mpsc::sync_channel(PIPELINE);
    let mut assets = Assets {
        worker: Some(Worker { requests, results }),
        ..Default::default()
    };
    assets.begin_frame();
    assets.focus(&game.path);
    for n in 0..MAX_WAITING {
        assets.lookup(request(&dir.path().join(n.to_string())));
    }
    let focused = |kind| Request {
        source: Source::Media(game.path.clone().into(), game.media(kind).unwrap()),
        raster: request(&game.path).raster,
    };
    assets.lookup(focused("image"));
    assets.lookup(focused("marquee"));
    assets.publish_demand();
    let first = rx.try_recv().unwrap();
    let second = rx.try_recv().unwrap();
    assert!(*first.upgrade().unwrap() == focused("image"));
    assert!(*second.upgrade().unwrap() == focused("marquee"));
    assets.begin_frame();
    assets.lookup(focused("marquee"));
    assets.publish_demand();
    assert!(
        first.upgrade().is_none(),
        "skip unseen work before reading files"
    );
    assert!(second.upgrade().is_some(), "reuse work still on screen");
    for _ in 0..PIPELINE {
        tx.send(None).unwrap();
    }
    assert!(!assets.update());
    assert!(!assets.pending());
    assert_eq!(assets.cache.len(), 1);
    assert!(assets.cache[0].request == focused("marquee"));
}

#[test]
fn animated_layout_retries_overflow_only_when_space_opens() {
    let (requests, rx) = mpsc::sync_channel(PIPELINE);
    let (tx, results) = mpsc::sync_channel(PIPELINE);
    let mut assets = Assets {
        worker: Some(Worker { requests, results }),
        ..Assets::default()
    };
    let image = Asset::Image(Bitmap {
        width: 512,
        height: 512,
        pixels: vec![0; 512 * 512 * 4].into(),
        aspect: 1.0,
    });
    let count = CACHE_BYTES / image.bytes();
    let key = |n: usize| request(Path::new(&n.to_string()));
    for n in 0..count {
        assert!(assets.insert(key(n), Some(image.clone())));
    }
    let mut decodes = 0;
    for frame in 0..=60 {
        assets.begin_frame();
        // The overflow image may be drawn before any of the residents.
        assert!(assets.lookup(key(count)).is_none());
        for n in 0..count {
            assert!(assets.lookup(key(n)).is_some());
        }
        assets.publish_demand();
        assert!(!assets.update());
        if let Ok(work) = rx.try_recv() {
            assert!(*work.upgrade().unwrap() == key(count));
            decodes += 1;
            tx.send(Some(image.clone())).unwrap();
            assert!(!assets.update());
        }
        assert!(!assets.pending());
        if frame == 0 {
            assert_eq!(decodes, 1);
        }
    }
    assert_eq!(decodes, 1);

    assets.begin_frame();
    assert!(assets.lookup(key(count)).is_none());
    for n in 1..count {
        assert!(assets.lookup(key(n)).is_some());
    }
    assert!(assets.pending());
    assets.publish_demand();
    assert!(*rx.try_recv().unwrap().upgrade().unwrap() == key(count));
    tx.send(Some(image)).unwrap();
    assert!(assets.update());
    assert!(assets.lookup(key(count)).is_some());
    assert!(!assets.pending());
}

#[test]
fn slot_overflow_is_bounded_and_only_retries_visible_requests() {
    let mut assets = Assets::default();
    let dir = tempfile::tempdir().unwrap();
    let key = |n: usize| request(&dir.path().join(n.to_string()));
    for n in 0..3 * MAX_ENTRIES {
        assert!(!assets.insert(key(n), None));
    }
    assert_eq!(assets.cache.len(), MAX_ENTRIES);
    assert_eq!(assets.overflow.len(), MAX_ENTRIES);
    assert!(!assets.pending());

    assets.begin_frame();
    for n in 0..=MAX_ENTRIES {
        assert!(assets.lookup(key(n)).is_none());
    }
    assert!(!assets.pending());

    assets.begin_frame();
    assert_eq!(assets.overflow.len(), 1);
    assert!(!assets.pending());
    assert!(assets.lookup(key(MAX_ENTRIES)).is_none());
    assert!(assets.pending());
    assert!(!finish(&mut assets));
    assert!(assets.overflow.is_empty());
    assert!(assets.cache.iter().any(|e| e.request == key(MAX_ENTRIES)));
}

#[test]
fn cache_evicts_oldest_without_churning_visible_images() {
    let mut assets = Assets::default();
    let bitmap = Bitmap {
        width: 512,
        height: 512,
        pixels: vec![0; 512 * 512 * 4].into(),
        aspect: 1.0,
    };
    let count = CACHE_BYTES / bitmap.pixels.len();
    let key = |n: usize| request(Path::new(&n.to_string()));
    for n in 0..count {
        assert!(assets.insert(key(n), Some(Asset::Image(bitmap.clone()))));
    }
    assert!(!assets.insert(key(count), Some(Asset::Image(bitmap.clone()))));
    assets.begin_frame();
    assert!(assets.lookup(key(0)).is_some());
    assert!(assets.insert(key(count), Some(Asset::Image(bitmap))));
    assert_eq!(assets.bytes, CACHE_BYTES);
    assert_eq!(assets.cache.len(), count);
    assert!(!assets.cache.iter().any(|e| e.request == key(1)));
}

#[test]
fn svg_allows_local_shapes_but_rejects_recursive_expansion_and_filters() {
    let r = request(Path::new("test"));
    let svg = |defs: &str, body: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><defs>{defs}</defs>{body}</svg>"#
        )
    };
    let shape = r#"<rect id="r" width="4" height="4"/>"#;
    let reference = r##"<use id="copy" href="#r"/>"##;
    let (_, pixels) = r.svg(svg(shape, reference).as_bytes()).unwrap();
    assert_eq!(pixels[3], 255);
    let recursive = r##"<g id="r"><use href="#r"/></g>"##;
    assert!(r.svg(svg(recursive, reference).as_bytes()).is_none());
    let filter = r#"<filter id="f"><feGaussianBlur stdDeviation="2"/></filter>"#;
    let filtered = r#"<rect width="4" height="4" filter="url(#f)"/>"#;
    assert!(r.svg(svg(filter, filtered).as_bytes()).is_none());
}

#[test]
fn a_new_download_retries_cached_and_outstanding_media_misses() {
    use retroflux_library::{Game, System};
    let dir = tempfile::tempdir().unwrap();
    let system = System::new(dir.path().join("roms/gb"), dir.path().join("ES-DE"));
    let game = Game::new(system.root.join("A.gb"), Arc::new(system));
    let mix = game.system.media.join("miximages/A.png");
    for in_flight in [false, true] {
        let mut assets = Assets::default();
        let fetch = |a: &mut Assets| {
            a.media(
                &game.path,
                game.media_key("image").unwrap(),
                request(&mix).raster,
            )
        };
        assets.begin_frame();
        assert!(fetch(&mut assets).is_none());
        if in_flight {
            assets.publish_demand();
        } else {
            assert!(!finish(&mut assets));
        }
        fs::create_dir_all(mix.parent().unwrap()).unwrap();
        fs::write(&mix, png()).unwrap();
        assets.retry_media(std::slice::from_ref(&game.path));
        assets.begin_frame();
        fetch(&mut assets);
        assert!(finish(&mut assets));
        if fetch(&mut assets).is_none() {
            assert!(finish(&mut assets));
        }
        assert!(fetch(&mut assets).is_some());
        fs::remove_file(&mix).unwrap();
    }
}

#[test]
fn media_tries_next_kind_after_corrupt_image_but_never_renders_svg() {
    use retroflux_library::{Game, System};
    let dir = tempfile::tempdir().unwrap();
    let system = System::new(dir.path().join("roms/gb"), dir.path().join("ES-DE"));
    let game = Game::new(system.root.join("A.gb"), Arc::new(system));
    let mix = game.system.media.join("miximages/A.png");
    let cover = game.system.media.join("covers/A.png");
    fs::create_dir_all(mix.parent().unwrap()).unwrap();
    fs::create_dir_all(cover.parent().unwrap()).unwrap();
    fs::write(
        &mix,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#,
    )
    .unwrap();
    fs::write(&cover, png()).unwrap();
    let mut r = request(&mix);
    r.source = Source::Media(game.path.clone().into(), game.media("image").unwrap());
    let Some(Asset::Image(bitmap)) = r.load() else {
        panic!()
    };
    assert_eq!((bitmap.width, bitmap.height), (2, 1));
}

#[test]
fn theme_webp_expands_opaque_pixels_and_resizes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("art.webp");
    image_webp::WebPEncoder::new(fs::File::create(&path).unwrap())
        .encode(&[1, 2, 3, 4, 5, 6], 2, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    let mut r = request(&path);
    r.raster.target = [4, 0];
    r.raster.nearest = true;
    let Some(Asset::Image(bitmap)) = r.load() else {
        panic!()
    };
    assert_eq!((bitmap.width, bitmap.height), (4, 2));
    assert_eq!(&bitmap.pixels[..8], &[1, 2, 3, 255, 1, 2, 3, 255]);
}

#[test]
fn static_grid_revisits_deferred_art_after_negative_results_and_settles() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("selected.png");
    fs::write(&path, png()).unwrap();
    for misses in [PIPELINE + MAX_WAITING, 3 * MAX_ENTRIES] {
        let mut assets = Assets::default();
        let mut visible = false;
        for frame in 0..4 {
            assets.begin_frame();
            for n in 0..misses {
                assets.lookup(request(&root.path().join(n.to_string())));
            }
            visible = assets.lookup(request(&path)).is_some();
            assert!(assets.waiting.len() <= MAX_WAITING);
            if !finish(&mut assets) {
                break;
            }
            assert!(frame < 3, "over-budget grid kept redrawing");
        }
        assert_eq!(visible, misses < MAX_ENTRIES);
        assert!(!assets.pending());
    }
}

#[test]
fn download_invalidates_only_the_physical_games_hits_and_misses() {
    use retroflux_library::{Game, System};
    let dir = tempfile::tempdir().unwrap();
    let system = Arc::new(System::new(
        dir.path().join("roms/gb"),
        dir.path().join("ES-DE"),
    ));
    let a = Game::new(system.root.join("A/Game.gb"), system.clone());
    let b = Game::new(system.root.join("B/Game.gb"), system);
    let mut assets = Assets::default();
    let theme = request(&a.path);
    let image = |game: &Game, kind| Request {
        source: Source::Media(game.path.clone().into(), game.media(kind).unwrap()),
        raster: theme.raster,
    };
    let hit = Asset::Image(Bitmap {
        width: 1,
        height: 1,
        pixels: vec![0; 4].into(),
        aspect: 1.,
    });
    for game in [&a, &b] {
        assets.insert(image(game, "image"), Some(hit.clone()));
        assets.insert(image(game, "marquee"), None);
    }
    assets.insert(theme.clone(), None);
    assets.retry_media(std::slice::from_ref(&a.path));
    assert_eq!(assets.bytes, 4);
    assert_eq!(assets.cache.len(), 3);
    for request in [theme.clone(), image(&b, "image"), image(&b, "marquee")] {
        assert!(assets.cache.iter().any(|entry| entry.request == request));
    }
}

#[test]
fn draining_a_full_batch_of_misses_dispatches_visible_overflow() {
    let (requests, rx) = mpsc::sync_channel(PIPELINE);
    let (tx, results) = mpsc::sync_channel(PIPELINE);
    let mut assets = Assets {
        worker: Some(Worker { requests, results }),
        ..Default::default()
    };
    let retry = request(Path::new("retry"));
    assets.overflow.push(Overflow {
        request: retry.clone(),
        bytes: 1,
        last_frame: 0,
    });
    assets.begin_frame();
    assets.lookup(retry.clone());
    for i in 0..PIPELINE {
        assets.lookup(request(Path::new(&i.to_string())));
    }
    assets.publish_demand();
    for _ in 0..PIPELINE {
        rx.try_recv().unwrap();
        tx.send(None).unwrap();
    }
    assert!(!assets.update());
    assert!(*rx.try_recv().unwrap().upgrade().unwrap() == retry);
}
