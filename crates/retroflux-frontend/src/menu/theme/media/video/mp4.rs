//! Strict, non-fragmented MP4 subset. Only read the movie index eagerly;
//! never follow data references or allocate from unchecked table counts.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::time::Duration;

use super::{MAX_REORDER, avc::Avc};

const MAX_FILE: u64 = 64 << 20;
const MAX_INDEX: u64 = 1 << 20;
const MAX_PACKET: usize = 1 << 20;
const MAX_FRAMES: usize = 7200;

#[derive(Default)]
pub(super) struct Sample {
    pub offset: u64,
    pub size: usize,
    pub display: usize,
    pub duration: Duration,
}

pub(super) fn open(file: &mut File) -> Option<(Avc, Vec<Sample>)> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut pos = 0;
    let mut movie = None;
    let mut media = None;
    for _ in 0..64 {
        if pos == meta.len() {
            break;
        }
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut header = [0; 8];
        file.read_exact(&mut header).ok()?;
        let mut start = pos + 8;
        let size = match word(&header)? {
            0 => meta.len() - pos,
            1 => {
                let mut large = [0; 8];
                file.read_exact(&mut large).ok()?;
                start += 8;
                u64::from_be_bytes(large)
            }
            n => u64::from(n),
        };
        pos = pos.checked_add(size)?;
        if pos < start || pos > meta.len() {
            return None;
        }
        match &header[4..] {
            b"moov" if movie.is_none() && pos - start <= MAX_INDEX => {
                let mut bytes = vec![0; (pos - start) as usize];
                file.read_exact(&mut bytes).ok()?;
                movie = Some(bytes);
            }
            b"mdat" if media.is_none() => media = Some(start..pos),
            b"moov" | b"mdat" | b"moof" => return None,
            _ => (),
        }
    }
    if pos != meta.len() {
        return None;
    }
    let movie = movie?;
    let media = media?;
    for (kind, track) in children(&movie)? {
        if kind != b"trak" {
            continue;
        }
        let mdia = child(track, b"mdia")?;
        if child(mdia, b"hdlr")?.get(8..12)? != b"vide" {
            continue;
        }
        let mdhd = child(mdia, b"mdhd")?;
        let scale_at = match *mdhd.first()? {
            0 => 12,
            1 => 20,
            _ => return None,
        };
        let timescale = word(mdhd.get(scale_at..)?)?;
        let minf = child(mdia, b"minf")?;
        let dref = child(child(minf, b"dinf")?, b"dref")?;
        if child(single_entry(dref)?, b"url ")? != [0, 0, 0, 1] {
            return None;
        }
        let stbl = child(minf, b"stbl")?;
        let avc = child(single_entry(child(stbl, b"stsd")?)?, b"avc1")?;
        let header = avc.first_chunk::<78>()?;
        if header[6..8] != [0, 1] {
            return None;
        }
        let dimension = |i| u16::from_be_bytes([header[i], header[i + 1]]) as usize;
        let decoder = Avc::new(child(&avc[78..], b"avcC")?, dimension(24), dimension(26))?;
        let mut samples = locations(stbl, media)?;
        timing(stbl, timescale, &mut samples)?;
        return Some((decoder, samples));
    }
    None
}

fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.first_chunk()?))
}

fn children(mut bytes: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let mut boxes = Vec::new();
    while !bytes.is_empty() {
        if boxes.len() >= 64 {
            return None;
        }
        let size = word(bytes)? as usize;
        let item = bytes.split_off(..size)?;
        boxes.push((item.get(4..8)?, item.get(8..)?));
    }
    Some(boxes)
}

fn child<'a>(bytes: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    optional(bytes, name)?
}

// Distinguish an absent optional box from a malformed or duplicate one.
fn optional<'a>(bytes: &'a [u8], name: &[u8; 4]) -> Option<Option<&'a [u8]>> {
    let mut matches = children(bytes)?
        .into_iter()
        .filter(|(kind, _)| kind == name);
    let data = matches.next().map(|(_, data)| data);
    matches.next().is_none().then_some(data)
}

fn single_entry(bytes: &[u8]) -> Option<&[u8]> {
    let data = bytes.strip_prefix(&[0, 0, 0, 0, 0, 0, 0, 1])?;
    (word(data)? as usize == data.len()).then_some(data)
}

fn table(bytes: &[u8], stride: usize) -> Option<std::slice::ChunksExact<'_, u8>> {
    let count = word(bytes.get(4..)?)? as usize;
    let data = bytes.get(8..)?;
    (count > 0 && count <= MAX_FRAMES && data.len() == count * stride)
        .then(|| data.chunks_exact(stride))
}

fn locations(stbl: &[u8], media: Range<u64>) -> Option<Vec<Sample>> {
    let sizes = child(stbl, b"stsz")?;
    let fixed = word(sizes.get(4..)?)? as usize;
    let count = word(sizes.get(8..)?)? as usize;
    let mut sizes = sizes.get(12..)?;
    if !(1..=MAX_FRAMES).contains(&count) || sizes.len() != if fixed == 0 { count * 4 } else { 0 } {
        return None;
    }
    let chunks = match (optional(stbl, b"stco")?, optional(stbl, b"co64")?) {
        (Some(t), None) => table(t, 4)?,
        (None, Some(t)) => table(t, 8)?,
        _ => return None,
    };
    let mut runs = table(child(stbl, b"stsc")?, 12)?.peekable();
    let mut per_chunk = 0;
    let mut end = media.start;
    let mut samples = Vec::with_capacity(count);
    for (index, chunk) in chunks.enumerate() {
        if let Some(run) = runs.peek()
            && word(run)? as usize == index + 1
        {
            per_chunk = word(&run[4..])? as usize;
            if word(&run[8..])? != 1 {
                return None;
            }
            runs.next();
        }
        let mut offset = if chunk.len() == 4 {
            u64::from(word(chunk)?)
        } else {
            u64::from_be_bytes(chunk.try_into().ok()?)
        };
        if offset < end || per_chunk == 0 || per_chunk > count - samples.len() {
            return None;
        }
        for _ in 0..per_chunk {
            let size = if fixed == 0 {
                word(sizes.split_off(..4)?)? as usize
            } else {
                fixed
            };
            if !(1..=MAX_PACKET).contains(&size) {
                return None;
            }
            end = offset.checked_add(size as u64)?;
            if end > media.end {
                return None;
            }
            samples.push(Sample {
                offset,
                size,
                ..Sample::default()
            });
            offset = end;
        }
    }
    (runs.next().is_none() && samples.len() == count).then_some(samples)
}

fn expand(table_bytes: &[u8], count: usize) -> Option<Vec<u32>> {
    let mut values = Vec::with_capacity(count);
    for run in table(table_bytes, 8)? {
        let n = word(run)? as usize;
        if n == 0 || n > count - values.len() {
            return None;
        }
        values.resize(values.len() + n, word(&run[4..])?);
    }
    (values.len() == count).then_some(values)
}

fn timing(stbl: &[u8], timescale: u32, samples: &mut [Sample]) -> Option<()> {
    if timescale == 0 {
        return None;
    }
    let count = samples.len();
    let deltas = expand(child(stbl, b"stts")?, count)?;
    let (offsets, signed) = match optional(stbl, b"ctts")? {
        Some(data) if *data.first()? <= 1 => (expand(data, count)?, data[0] == 1),
        Some(_) => return None,
        None => (vec![0; count], false),
    };
    let mut dts = 0i64;
    let mut order = Vec::with_capacity(count);
    for (i, offset) in offsets.into_iter().enumerate() {
        if deltas[i] == 0 {
            return None;
        }
        let offset = if signed {
            i64::from(offset as i32)
        } else {
            i64::from(offset)
        };
        order.push((dts + offset, i));
        dts += i64::from(deltas[i]);
    }
    // The codec emits decode order. Adjacent presentation timestamps give
    // the actual display intervals, even with signed offsets and variable FPS.
    order.sort_unstable();
    for (display, &(pts, index)) in order.iter().enumerate() {
        // Before presenting frame n, n frames have already been drained.
        // An early reference displayed much later only occupies one slot;
        // what matters is how late the next required sample can arrive.
        if index > display + MAX_REORDER {
            return None;
        }
        let ticks = order
            .get(display + 1)
            .map_or(i64::from(deltas[index]), |next| next.0 - pts);
        let nanos = u64::try_from(ticks).ok()?.checked_mul(1_000_000_000)? / u64::from(timescale);
        if nanos == 0 {
            return None;
        }
        samples[index].display = display;
        samples[index].duration = Duration::from_nanos(nanos);
    }
    Some(())
}

#[test]
fn one_early_reference_uses_one_slot_even_when_displayed_last() {
    let words = [
        24,
        u32::from_be_bytes(*b"stts"),
        0,
        1,
        6,
        1,
        32,
        u32::from_be_bytes(*b"ctts"),
        0,
        2,
        1,
        6,
        5,
        0,
    ];
    let stbl: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut samples: [Sample; 6] = Default::default();
    timing(&stbl, 1000, &mut samples).unwrap();
    assert_eq!(samples.map(|s| s.display), [5, 0, 1, 2, 3, 4]);
    // Conversely, delaying the first five frames requires five buffer slots.
    let mut late = words;
    late[10] = 5;
    late[12] = 1;
    let stbl: Vec<_> = late.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut samples: [Sample; 6] = Default::default();
    assert!(timing(&stbl, 1000, &mut samples).is_none());
}

#[test]
fn signed_offsets_yield_variable_display_intervals_not_decode_deltas() {
    let words = [
        24,
        u32::from_be_bytes(*b"stts"),
        0,
        1,
        4,
        30,
        40,
        u32::from_be_bytes(*b"ctts"),
        1 << 24,
        3,
        1,
        0,
        1,
        60,
        2,
        (-40i32) as u32,
    ];
    let stbl: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut samples: [Sample; 4] = Default::default();
    timing(&stbl, 1000, &mut samples).unwrap();
    assert_eq!(
        samples.map(|s| (s.display, s.duration.as_millis())),
        [(0, 20), (3, 30), (1, 30), (2, 40)]
    );
}
