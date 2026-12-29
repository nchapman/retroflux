//! Red Book position packets. The caller supplies the exact control/ADR byte:
//! some drive interfaces don't expose the standard data-track value (0x41).

/// Packed decimal, retaining the low byte for times over 99 minutes (GD-ROM).
pub fn bcd(value: u32) -> u8 {
    ((value / 10) as u8) << 4 | (value % 10) as u8
}

/// Convert frames at 75 Hz to packed decimal minutes, seconds, frames.
pub fn msf(frames: u32) -> [u8; 3] {
    [bcd(frames / 4500), bcd(frames / 75 % 60), bcd(frames % 75)]
}

/// A position selected by a drive from its track list, before wire encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub control_adr: u8,
    /// Binary track number, or 0xaa for lead-out.
    pub track: u8,
    pub index: u8,
    pub relative: u32,
    /// Absolute time in frames, including lead-in.
    pub absolute: u32,
}

impl Position {
    /// Standard index 00 countdown / index 01 elapsed position for a track.
    pub fn at(track: u8, data: bool, start: u32, absolute: u32) -> Self {
        Self {
            control_adr: if data { 0x41 } else { 1 },
            track,
            index: u8::from(absolute >= start),
            relative: absolute.abs_diff(start),
            absolute,
        }
    }

    /// Twelve Q bytes, including complemented big-endian CRC-16.
    pub fn q(self) -> [u8; 12] {
        let mut q = [0; 12];
        q[0] = self.control_adr;
        q[1] = if self.track == 0xaa {
            0xaa
        } else {
            bcd(self.track.into())
        };
        q[2] = bcd(self.index.into());
        q[3..6].copy_from_slice(&msf(self.relative));
        q[7..10].copy_from_slice(&msf(self.absolute));
        const CRC: crc::Crc<u16> = crc::Crc::<u16>::new(&crc::CRC_16_XMODEM);
        let checksum = !CRC.checksum(&q[..10]);
        q[10..].copy_from_slice(&checksum.to_be_bytes());
        q
    }

    /// Interleaved P-W subcode with only Q populated (bit 6, MSB first).
    pub fn interleaved(self) -> [u8; 96] {
        let q = self.q();
        std::array::from_fn(|i| (q[i / 8] >> (7 - i % 8) & 1) << 6)
    }
}
