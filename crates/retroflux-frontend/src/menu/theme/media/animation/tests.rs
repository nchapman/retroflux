use std::time::Duration;

use gif::{DisposalMethod, Encoder, Frame};
use serde_json::json;
use tempfile::NamedTempFile;

use super::{Animation, MAX_BYTES, frame_at};

#[test]
fn absolute_clock_skips_frames_and_holds_the_last_endpoint() {
    let sample = |time, direction, count| {
        let (index, next) = frame_at(
            &[0, 20, 60, 120],
            Duration::from_nanos(time),
            2.,
            direction,
            count,
        );
        (index, next.map(|d| d.as_nanos()))
    };
    assert_eq!(sample(0, "normal", 0), (0, Some(10)));
    assert_eq!(sample(130, "normal", 0), (1, Some(150)));
    assert_eq!(sample(90, "normal", 2), (2, None));
    assert_eq!(sample(29, "reverse", 1), (2, Some(30)));
    assert_eq!(sample(50, "reverse", 1), (0, None));
    assert_eq!(sample(60, "alternate", 1), (1, Some(80)));
    assert_eq!(sample(80, "alternate", 1), (0, None));
    assert_eq!(sample(60, "alternateReverse", 0), (1, Some(80)));
    assert_eq!(sample(80, "alternateReverse", 2), (2, Some(110)));
    assert_eq!(sample(160, "alternateReverse", 2), (2, None));
}

fn open(data: &[u8], target: [u32; 2]) -> Option<Animation> {
    let file = NamedTempFile::new().unwrap();
    std::fs::write(file.path(), data).unwrap();
    Animation::open(file.path(), target)
}

#[test]
fn gif_composites_before_disposal_and_can_seek_backwards() {
    use DisposalMethod::{Background, Keep, Previous};
    let mut bytes = vec![];
    {
        let mut encoder = Encoder::new(
            &mut bytes,
            3,
            1,
            &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
        )
        .unwrap();
        for (left, pixels, delay, dispose) in [
            (0, vec![1, 1, 1], 2, Keep),
            (0, vec![2, 0], 4, Previous),
            (1, vec![3], 6, Background),
            (2, vec![2], 8, Keep),
        ] {
            let mut frame = Frame::from_indexed_pixels(pixels.len() as u16, 1, pixels, Some(0));
            frame.left = left;
            frame.delay = delay;
            frame.dispose = dispose;
            encoder.write_frame(&frame).unwrap();
        }
    }
    let mut gif = open(&bytes, [3, 1]).unwrap();
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    for (ms, expected, next) in [
        (120, [red, [0; 4], green], 200),
        (60, [red, blue, red], 120),
        (20, [green, red, red], 60),
        (200, [red; 3], 220),
    ] {
        let (image, due) = gif
            .sample(Duration::from_millis(ms), 1., "normal", 0)
            .unwrap();
        assert_eq!(&*image.pixels, expected.as_flattened());
        assert_eq!(due, Some(Duration::from_millis(next)));
    }
    bytes[6..10].fill(255);
    assert!(open(&bytes, [3, 1]).is_none());
}

#[test]
fn lottie_interpolates_keyframes_from_in_point_and_returns_straight_rgba() {
    let doc = json!({"v":"5.9.0", "w":40, "h":20, "ip":10, "op":13, "fr":10,
        "layers":[{"ty":4,"ip":10,"op":13,"ks":{"p":{"a":1,"k":[
            {"t":10,"s":[6,10,0],"e":[34,10,0]}, {"t":12}
        ]}},"shapes":[
            {"ty":"el","d":2,"p":{"k":[0,0]},"s":{"k":[10,10]}},
            {"ty":"fl","c":{"k":[1,0,0,1]},"o":{"k":50}}
        ]}]
    });
    let mut animation = open(doc.to_string().as_bytes(), [20, 20]).unwrap();
    for (ms, center) in [(0, 3), (100, 10), (200, 17)] {
        let (image, due) = animation
            .sample(Duration::from_millis(ms), 1., "normal", 1)
            .unwrap();
        assert_eq!([image.width, image.height], [20, 10]);
        let row = &image.pixels.as_chunks::<4>().0[100..120];
        assert_eq!(&row[center][..3], &[255, 0, 0]);
        assert!((127..=128).contains(&row[center][3]));
        assert_eq!(row[if center == 3 { 19 } else { 0 }], [0; 4]);
        assert_eq!(due, (ms < 200).then(|| Duration::from_millis(ms + 100)));
    }
}

#[test]
fn lottie_solids_in_precomps_and_single_frame_hold() {
    let doc = json!({"w":1024,"h":512,"ip":0,"op":1,"fr":30,
        "layers":[{"ty":0,"refId":"icon","ip":0,"op":1,"w":1024,"h":512}],
        "assets":[{"id":"icon","layers":[{"ty":1,"ip":0,"op":1,"sw":1024,"sh":512,"sc":"#00ff00"}]}]
    });
    let mut animation = open(doc.to_string().as_bytes(), [2048, 2048]).unwrap();
    let (image, deadline) = animation
        .sample(Duration::ZERO, 1., "alternateReverse", 0)
        .unwrap();
    assert_eq!([image.width, image.height], [512, 256]);
    assert_eq!(&image.pixels[..4], &[0, 255, 0, 255]);
    assert_eq!(deadline, None);
}

#[test]
fn rejects_oversized_malformed_and_recursive_sources() {
    let file = NamedTempFile::new().unwrap();
    file.as_file().set_len(MAX_BYTES + 1).unwrap();
    assert!(Animation::open(file.path(), [16, 16]).is_none());
    assert!(open(b"GIF89a", [16, 16]).is_none());
    assert!(open(b"{", [16, 16]).is_none());
    let precomp = json!({"ty":0,"refId":"self","ip":0,"op":20,"w":20,"h":20});
    let mut doc = json!({"w":20,"h":20,"ip":0,"op":20,"fr":20,"layers":[precomp],
        "assets":[{"id":"self","layers":[precomp]}]});
    assert!(open(doc.to_string().as_bytes(), [16, 16]).is_none());
    doc["layers"] = json!([{"ty":4,"ip":0,"op":20,"shapes":[{"ty":"sr","pt":{"k":999999}}]}]);
    assert!(open(doc.to_string().as_bytes(), [16, 16]).is_none());
}

#[test]
fn gradient_is_clipped_by_a_vector_mask() {
    let doc = json!({"w":20,"h":10,"ip":0,"op":1,"fr":24,
        "layers":[{"ty":4,"ip":0,"op":1,
            "masksProperties":[{"mode":"a","pt":{"k":{"c":true,
                "v":[[0,0],[20,0],[20,5],[0,5]],
                "i":[[0,0],[0,0],[0,0],[0,0]],"o":[[0,0],[0,0],[0,0],[0,0]]
            }}}],
            "shapes":[
                {"ty":"rc","p":{"k":[10,5]},"s":{"k":[20,10]}},
                {"ty":"gf","s":{"k":[0,0]},"e":{"k":[20,0]},"o":{"k":100},"t":1,
                 "g":{"p":2,"k":{"k":[0,1,0,0,1,0,0,1]}}}
            ]
        }]
    });
    let mut animation = open(doc.to_string().as_bytes(), [20, 10]).unwrap();
    let (image, _) = animation.sample(Duration::ZERO, 1., "normal", 0).unwrap();
    let pixels = image.pixels.as_chunks::<4>().0;
    assert!(pixels[40][0] > 230 && pixels[59][2] > 230);
    assert_eq!(pixels[140], [0; 4]);
}

#[test]
fn animated_repeater_is_bounded_at_the_sampled_frame() {
    let doc = json!({"w":20,"h":10,"ip":0,"op":2,"fr":10,
        "layers":[{"ty":4,"ip":0,"op":2,"shapes":[
            {"ty":"rc","p":{"k":[5,5]},"s":{"k":[10,10]}},
            {"ty":"fl","c":{"k":[1,0,0,1]}},
            {"ty":"rp","c":{"a":1,"k":[{"t":0,"s":[2]},{"t":1,"s":[999999]}]},
             "tr":{"p":{"k":[10,0]},"a":{"k":[0,0]},"s":{"k":[100,100]},"r":{"k":0}}}
        ]}]
    });
    let mut animation = open(doc.to_string().as_bytes(), [20, 10]).unwrap();
    let (image, _) = animation.sample(Duration::ZERO, 1., "normal", 0).unwrap();
    assert_eq!(image.pixels.as_chunks::<4>().0[15], [255, 0, 0, 255]);
    assert!(
        animation
            .sample(Duration::from_millis(100), 1., "normal", 0)
            .is_none()
    );
}
