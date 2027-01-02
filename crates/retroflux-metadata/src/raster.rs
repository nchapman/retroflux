//! Bounded file reads and still image decoding for browser and theme workers.
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;

use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::{JpegDecoder, JpegScale};

pub const MAX_FILE: u64 = 8 * 1024 * 1024;
pub const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: u32 = 2048 * 2048;

/// Read a regular file, limiting the read even if the file grows.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    Some(bytes)
}

/// Straight RGBA8 pixels. Reduced JPEG decoding can round each axis separately;
/// use the original dimensions to compute the intended aspect ratio.
pub struct Decoded {
    pub original: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// `jpeg_target` may request a reduced JPEG decode or return None for full resolution.
pub fn decode(
    bytes: &[u8],
    max_side: u32,
    jpeg_target: impl FnOnce(u32, u32) -> Option<[u32; 2]>,
) -> Option<Decoded> {
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    let max_side = max_side.min(MAX_SIDE);
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes, max_side)
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        jpeg(bytes, max_side, jpeg_target)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
        webp(bytes, max_side)
    } else {
        None
    }
}

fn check_size(width: u32, height: u32, max_side: u32) -> Option<()> {
    (width > 0
        && height > 0
        && width <= max_side
        && height <= max_side
        && width * height <= MAX_PIXELS)
        .then_some(())
}

fn png(bytes: &[u8], max_side: u32) -> Option<Decoded> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 16 * 1024 * 1024,
    });
    decoder.ignore_checksums(false);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let (width, height) = decoder.read_header_info().ok()?.size();
    check_size(width, height, max_side)?;
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
            .collect(),
        _ => return None,
    };
    Some(Decoded {
        original: [width, height],
        width,
        height,
        pixels: rgba,
    })
}

fn jpeg(
    bytes: &[u8],
    max_side: u32,
    target: impl FnOnce(u32, u32) -> Option<[u32; 2]>,
) -> Option<Decoded> {
    let options = DecoderOptions::default()
        .set_max_width(max_side as usize)
        .set_max_height(max_side as usize)
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.dimensions()?;
    let original = [w as u32, h as u32];
    check_size(original[0], original[1], max_side)?;
    // Use reduced IDCT for thumbnails, but don't blur pixel art.
    if let Some([tw, th]) = target(original[0], original[1]) {
        for scale in [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half] {
            let Some((sw, sh)) = decoder.scaled_dimensions(scale) else {
                break;
            };
            if sw >= tw as usize && sh >= th as usize {
                decoder.set_options(options.jpeg_set_scale(scale));
                break;
            }
        }
    }
    let (w, h) = decoder.output_dimensions()?;
    let pixels = decoder.decode().ok()?;
    if pixels.len() != w * h * 4 {
        return None;
    }
    Some(Decoded {
        original,
        width: w as u32,
        height: h as u32,
        pixels,
    })
}

/// Check the container and frame headers without expanding the compressed pixels.
/// Corruption inside the compressed stream is detected only on display.
pub(crate) fn valid_webp_download(bytes: &[u8]) -> bool {
    bytes.len() as u64 <= MAX_FILE && webp_decoder(bytes, MAX_SIDE, WebpCheck::Download).is_some()
}

enum WebpCheck {
    Download,
    Decode,
}

fn webp_decoder(
    bytes: &[u8],
    max_side: u32,
    check: WebpCheck,
) -> Option<image_webp::WebPDecoder<Cursor<&[u8]>>> {
    let decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    check_size(width, height, max_side)?;
    if decoder.is_animated() || !valid_webp_chunks(bytes, width, height, check) {
        return None;
    }
    Some(decoder)
}

fn webp(bytes: &[u8], max_side: u32) -> Option<Decoded> {
    let mut decoder = webp_decoder(bytes, max_side, WebpCheck::Decode)?;
    let (width, height) = decoder.dimensions();
    let mut pixels = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut pixels).ok()?;
    if !decoder.has_alpha() {
        pixels = pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect();
    }
    Some(Decoded {
        original: [width, height],
        width,
        height,
        pixels,
    })
}

// image-webp 0.2.5 checks lossy frame dimensions against the VP8X canvas
// only *after* allocating the frame. Validate the inner header first.
// LosslessDecoder::decode_frame checks VP8L dimensions before transforms.
fn valid_webp_chunks(bytes: &[u8], width: u32, height: u32, check: WebpCheck) -> bool {
    let length = |chunk: &[u8]| u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
    if length(bytes) != bytes.len() - 8 {
        return false;
    }
    let download = matches!(check, WebpCheck::Download);
    let mut alpha_expected = false;
    let mut alpha_seen = false;
    let mut frame_seen = false;
    let mut chunks = &bytes[12..];
    while chunks.len() >= 8 {
        let len = length(chunks);
        if len > chunks.len() - 8 {
            return false;
        }
        let data = &chunks[8..8 + len];
        match &chunks[..4] {
            b"ANMF" | b"ANIM" => return false,
            // For VP8X, image-webp 0.2.5 defers inner frame and alpha header
            // checks to read_image, which the downloader deliberately skips.
            b"VP8X" if download => {
                if len != 10 || chunks.len() != bytes.len() - 12 {
                    return false;
                }
                alpha_expected = data[0] & 0x10 != 0;
            }
            b"ALPH" if download => {
                if !alpha_expected
                    || alpha_seen
                    || frame_seen
                    || len < 2
                    || data[0] & 0x30 > 0x10
                    || data[0] & 3 > 1
                    || (data[0] & 3 == 0 && len != 1 + (width * height) as usize)
                {
                    return false;
                }
                alpha_seen = true;
            }
            b"VP8L" if download => {
                if frame_seen || alpha_seen || len <= 5 || data[0] != 0x2f {
                    return false;
                }
                let header = u32::from_le_bytes(data[1..5].try_into().unwrap());
                if header >> 29 != 0
                    || (header & 0x3fff) + 1 != width
                    || ((header >> 14) & 0x3fff) + 1 != height
                {
                    return false;
                }
                frame_seen = true;
            }
            b"VP8 " => {
                let dimension = |lo, hi| u32::from(u16::from_le_bytes([lo, hi]) & 0x3fff);
                if len < 10
                    || dimension(data[6], data[7]) != width
                    || dimension(data[8], data[9]) != height
                {
                    return false;
                }
                if download {
                    let partition = u32::from_le_bytes([data[0], data[1], data[2], 0]) >> 5;
                    if frame_seen
                        || alpha_seen != alpha_expected
                        // Visible keyframe, VP8 profile 0..=3.
                        || data[0] & 0x19 != 0x10
                        || data[3..6] != [0x9d, 1, 0x2a]
                        || partition == 0
                        || partition as usize >= len - 10
                    {
                        return false;
                    }
                    frame_seen = true;
                }
            }
            _ => {}
        }
        let Some(rest) = chunks.get(8 + len.next_multiple_of(2)..) else {
            return false;
        };
        chunks = rest;
    }
    chunks.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_require_a_complete_bounded_still_webp() {
        let mut bytes = Vec::new();
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&[1, 2, 3], 1, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        assert!(valid_webp_download(&bytes));
        for end in 0..bytes.len() {
            assert!(!valid_webp_download(&bytes[..end]));
        }
        // Keep RIFF consistent while appending animation, a duplicate frame,
        // or an odd-length chunk missing its padding byte.
        for suffix in [
            &b"ANIM\x06\0\0\0\0\0\0\0\0\0"[..],
            &bytes[12..],
            b"JUNK\x01\0\0\0x",
        ] {
            let mut invalid = bytes.clone();
            invalid.extend_from_slice(suffix);
            let size = invalid.len() as u32 - 8;
            invalid[4..8].copy_from_slice(&size.to_le_bytes());
            assert!(!valid_webp_download(&invalid));
        }
        for (width, height) in [(MAX_SIDE + 1, 1), (2049, 2048)] {
            let header = (width - 1) | ((height - 1) << 14);
            bytes[21..25].copy_from_slice(&header.to_le_bytes());
            assert!(!valid_webp_download(&bytes));
        }
        bytes[21..25].fill(0);
        // A consistent RIFF size cannot make a header-only VP8L frame valid.
        bytes.truncate(26);
        bytes[4..8].copy_from_slice(&18u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&5u32.to_le_bytes());
        assert!(!valid_webp_download(&bytes));
    }

    #[test]
    fn lossless_webp_rejects_a_frame_larger_than_its_extended_canvas() {
        let mut plain = Vec::new();
        image_webp::WebPEncoder::new(&mut plain)
            .encode(&[1, 2, 3], 1, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        // Extend the simple file with a 1x1 VP8X canvas.
        let mut bytes = plain[..12].to_owned();
        bytes.extend_from_slice(b"VP8X\x0a\0\0\0");
        bytes.extend_from_slice(&[0; 10]);
        bytes.extend_from_slice(&plain[12..]);
        let size = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(webp(&bytes, 1).unwrap().original, [1, 1]);
        let chunk = bytes.windows(4).position(|s| s == b"VP8L").unwrap();
        assert!(valid_webp_download(&bytes));
        for (offset, value) in [(20, 2), (chunk + 8, 0), (chunk + 12, 0x20)] {
            let mut invalid = bytes.clone();
            invalid[offset] = value;
            assert!(!valid_webp_download(&invalid));
        }
        bytes[chunk + 9] = 1; // a 2x1 lossless frame
        assert!(webp(&bytes, 1).is_none());
        assert!(!valid_webp_download(&bytes));
    }

    #[test]
    fn lossy_webp_checks_both_canvas_and_inner_frame_before_decode() {
        let mut bytes = Vec::new();
        let mut encoder = image_webp::WebPEncoder::new(&mut bytes);
        let mut params = image_webp::EncoderParams::default();
        params.use_lossy = true;
        encoder.set_params(params);
        encoder
            .encode(
                &[20, 30, 40, 50].repeat(16 * 16),
                16,
                16,
                image_webp::ColorType::Rgba8,
            )
            .unwrap();
        let image = webp(&bytes, 16).unwrap();
        assert_eq!(image.original, [16, 16]);
        assert_eq!(image.pixels[3], 50);
        assert!(webp(&bytes, 15).is_none());
        assert!(webp(&bytes[..bytes.len() - 1], 16).is_none());
        let frame = bytes.windows(4).position(|tag| tag == b"VP8 ").unwrap();
        assert!(valid_webp_download(&bytes));
        let alpha = bytes.windows(4).position(|tag| tag == b"ALPH").unwrap();
        for (offset, value) in [
            (alpha, 0),
            (alpha + 8, 3),
            (frame + 11, 0),
            (frame + 10, 255),
        ] {
            let mut invalid = bytes.clone();
            invalid[offset] = value;
            assert!(!valid_webp_download(&invalid));
        }
        bytes[frame + 14..frame + 16].copy_from_slice(&16383u16.to_le_bytes());
        assert!(!valid_webp_download(&bytes));
        assert!(webp_decoder(&bytes, 16, WebpCheck::Decode).is_none());
    }
}
