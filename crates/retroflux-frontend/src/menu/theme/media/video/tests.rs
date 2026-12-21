use super::*;
use std::process::Command;

fn atom(name: &[u8; 4], contents: &[u8]) -> Vec<u8> {
    let size = (contents.len() as u32 + 8).to_be_bytes();
    [&size[..], name, contents].concat()
}

// SPS, PPS and IDR from ffmpeg -f lavfi -i color=red:size=32x24:rate=5
// -frames:v 1 -c:v libx264 -profile:v baseline -bsf:v filter_units=remove_types=6.
pub(in crate::menu::theme) fn red() -> Vec<u8> {
    let config = [
        1, 66, 192, 10, 255, 225, 0, 23, 103, 66, 192, 10, 217, 9, 126, 92, 4, 64, 0, 0, 3, 0, 64,
        0, 0, 3, 2, 131, 196, 137, 146, 1, 0, 5, 104, 203, 131, 203, 32,
    ];
    let packet = [
        0, 0, 0, 22, 101, 136, 132, 15, 241, 24, 160, 0, 38, 251, 28, 0, 4, 112, 99, 128, 0, 171,
        148, 157, 117, 224,
    ];
    let mut entry = vec![0; 78];
    entry[7] = 1;
    entry[25] = 32;
    entry[27] = 24;
    entry.extend(atom(b"avcC", &config));
    let words = |values: &[u32]| {
        values
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let stbl = atom(
        b"stbl",
        &[
            atom(b"stsd", &[words(&[0, 1]), atom(b"avc1", &entry)].concat()),
            atom(b"stsz", &words(&[0, packet.len() as u32, 1])),
            atom(b"stsc", &words(&[0, 1, 1, 1, 1])),
            atom(b"stco", &words(&[0, 1, 8])),
            atom(b"stts", &words(&[0, 1, 1, 200])),
        ]
        .concat(),
    );
    let dref = atom(
        b"dref",
        &[words(&[0, 1]), atom(b"url ", &words(&[1]))].concat(),
    );
    let mdia = atom(
        b"mdia",
        &[
            atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
            atom(b"mdhd", &words(&[0, 0, 0, 1000])),
            atom(b"minf", &[atom(b"dinf", &dref), stbl].concat()),
        ]
        .concat(),
    );
    [atom(b"mdat", &packet), atom(b"moov", &atom(b"trak", &mdia))].concat()
}

fn open(bytes: &[u8]) -> Option<Video> {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), bytes).unwrap();
    Video::open(file.path(), [16, 16])
}

#[test]
fn cropped_baseline_frame_has_duration_and_opaque_color() {
    let mut video = open(&red()).unwrap();
    let (frame, duration) = video.next().unwrap();
    assert_eq!(duration, Duration::from_millis(200));
    assert_eq!([frame.width, frame.height], [16, 12]);
    assert_eq!(frame.pixels.len(), 16 * 12 * 4);
    assert!(
        frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] >= 250 && p[1] < 5 && p[2] < 5 && p[3] == 255)
    );
    assert!(video.next().is_none());
}

#[test]
fn rejects_external_data_bad_offsets_counts_and_unchecked_parameter_sets() {
    let bytes = red();
    for tag in [b"url ", b"stco", b"stsz", b"stsc", b"stts", b"avcC"] {
        let mut corrupt = bytes.clone();
        let pos = corrupt.windows(4).position(|b| b == tag).unwrap() + 4;
        if tag == b"url " {
            corrupt[pos + 3] = 0;
        } else {
            corrupt[pos + 8..pos + 12].fill(255);
        }
        assert!(open(&corrupt).is_none(), "{tag:?}");
    }
    assert!(open(&bytes[..bytes.len() - 1]).is_none());
    for bad in [[0, 0, 1, 103], [103, 1, 2, 3], [0xff; 4]] {
        let mut corrupt = bytes.clone();
        corrupt[12..16].copy_from_slice(&bad);
        assert!(open(&corrupt).unwrap().next().is_none());
    }
    let mut hidden = bytes.clone();
    hidden[20..24].copy_from_slice(&[0, 0, 1, 103]);
    assert!(open(&hidden).unwrap().next().is_none());
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), bytes).unwrap();
    file.as_file().set_len((64 << 20) + 1).unwrap();
    assert!(Video::open(file.path(), [16, 16]).is_none());
}

#[test]
fn rejects_oversized_sequence_before_decode() {
    // avcC from ffmpeg's libx264 encoding of color=size=1920x1080.
    let config = [
        1, 100, 0, 40, 255, 225, 0, 27, 103, 100, 0, 40, 172, 217, 64, 120, 2, 39, 229, 192, 68, 0,
        0, 3, 0, 4, 0, 0, 3, 0, 200, 60, 96, 198, 88, 1, 0, 6, 104, 235, 227, 203, 34, 192, 253,
        248, 248, 0,
    ];
    assert!(avc::Avc::new(&config, 1920, 1080).is_none());
    assert!(avc::Avc::new(&config, 320, 180).is_none());
}

#[test]
#[ignore = "requires local ffmpeg with libx264"]
fn synthetic_mp4_with_audio_and_b_frames() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.mp4");
    for profile in ["baseline", "main", "high"] {
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=25",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-t",
                "1",
                "-c:v",
                "libx264",
                "-profile:v",
                profile,
                "-bf",
                if profile == "baseline" { "0" } else { "3" },
                "-movflags",
                "+faststart",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let reference = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-an", "-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert!(reference.status.success());
        let mut video = Video::open(&path, [640, 480]).unwrap();
        assert_eq!(reference.stdout.len(), 320 * 180 * 4 * 25);
        for (n, expected) in reference.stdout.chunks(320 * 180 * 4).enumerate() {
            let (picture, duration) = video.next().unwrap();
            assert_eq!([picture.width, picture.height], [320, 180]);
            assert_eq!(duration, Duration::from_millis(40));
            let error: usize = picture
                .pixels
                .iter()
                .zip(expected)
                .map(|(a, b)| a.abs_diff(*b) as usize)
                .sum();
            assert!(error < expected.len() * 2, "{profile} frame {n}: {error}");
        }
        assert!(video.next().is_none());
    }
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let mut video = Video::open(&path, [u32::MAX; 2]).unwrap();
    let (frame, _) = video.next().unwrap();
    assert_eq!([frame.width, frame.height], [512, 288]);
}
