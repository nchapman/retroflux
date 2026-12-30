use crate::{Channel, capture::RUMBLE_BYTES};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteDifference {
    pub offset: usize,
    pub reference: u8,
    pub candidate: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RumbleDifference {
    pub port: usize,
    pub motor: &'static str,
    pub reference: u16,
    pub candidate: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub channel: Channel,
    /// First unequal memory byte, absent for length-only and non-memory differences.
    pub byte: Option<ByteDifference>,
    /// First unequal motor in port order, weak before strong.
    pub rumble: Option<RumbleDifference>,
    pub detail: String,
}

/// Compare normalized capture bytes or raw memory in reference/candidate order.
pub fn difference(channel: Channel, a: &[u8], b: &[u8]) -> Option<Difference> {
    if a == b {
        return None;
    }
    let offset = a.iter().zip(b).position(|(x, y)| x != y);
    if channel == Channel::Rumble {
        // Lab transition summaries pad the levels to a digest slot.
        let rumble = offset
            .filter(|&i| i < RUMBLE_BYTES && a.len().min(b.len()) >= RUMBLE_BYTES)
            .map(|i| {
                let index = i / 2;
                let strength = |bytes: &[u8]| u16::from_le_bytes(bytes.as_chunks::<2>().0[index]);
                RumbleDifference {
                    port: index / 2,
                    motor: ["weak", "strong"][index % 2],
                    reference: strength(a),
                    candidate: strength(b),
                }
            });
        let detail = match &rumble {
            Some(r) => format!(
                "port {} (P{}) {}: {} vs {}",
                r.port,
                r.port + 1,
                r.motor,
                r.reference,
                r.candidate
            ),
            None => "invalid motor levels".into(),
        };
        return Some(Difference {
            channel,
            byte: None,
            rumble,
            detail,
        });
    }
    Some(Difference {
        rumble: None,
        channel,
        byte: match channel {
            Channel::Video | Channel::Audio | Channel::Av => None,
            _ => offset.map(|offset| ByteDifference {
                offset,
                reference: a[offset],
                candidate: b[offset],
            }),
        },
        detail: detail(channel, a, b, offset),
    })
}

fn detail(channel: Channel, a: &[u8], b: &[u8], offset: Option<usize>) -> String {
    match channel {
        Channel::Av => format!(
            "{} vs {}",
            String::from_utf8_lossy(a),
            String::from_utf8_lossy(b)
        ),
        Channel::Video => {
            // A caller outside Capture may supply a truncated observation.
            if [a, b].iter().any(|v| !v.is_empty() && v.len() < 12) {
                return "invalid video header".into();
            }
            fn header(data: &[u8]) -> [u32; 3] {
                if data.is_empty() {
                    return [0; 3];
                }
                std::array::from_fn(|i| {
                    u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap())
                })
            }
            let [w, h, n] = header(a);
            let [other_w, other_h, other_n] = header(b);
            if [w, h, n] != [other_w, other_h, other_n] {
                return format!(
                    "{w}x{h} ({n} presentations) vs {other_w}x{other_h} ({other_n} presentations)"
                );
            }
            let Some(i) = offset else {
                return format!("{} vs {} bytes", a.len(), b.len());
            };
            let pixel = (i - 12) / 4;
            let start = 12 + pixel * 4;
            if w == 0 || start + 4 > a.len().min(b.len()) {
                return "invalid video pixels".into();
            }
            let rgb = |bytes: &[u8]| {
                format!(
                    "#{:02x}{:02x}{:02x}",
                    bytes[start],
                    bytes[start + 1],
                    bytes[start + 2]
                )
            };
            format!(
                "pixel ({}, {}): {} vs {}",
                pixel % w as usize,
                pixel / w as usize,
                rgb(a),
                rgb(b)
            )
        }
        Channel::Audio if !a.len().is_multiple_of(4) || !b.len().is_multiple_of(4) => {
            "invalid stereo samples".into()
        }
        Channel::Audio => match offset {
            None => format!("{} vs {} stereo samples", a.len() / 4, b.len() / 4),
            Some(i) => {
                let sample = |bytes: &[u8]| {
                    i16::from_le_bytes(bytes[i / 2 * 2..i / 2 * 2 + 2].try_into().unwrap())
                };
                let side = if i % 4 < 2 { "left" } else { "right" };
                format!("sample {} {side}: {} vs {}", i / 4, sample(a), sample(b))
            }
        },
        _ => match offset {
            None => format!("{} vs {} bytes", a.len(), b.len()),
            Some(i) => format!("offset {i:#06x}: {:#04x} vs {:#04x}", a[i], b[i]),
        },
    }
}
