//! rusty_h264 0.19.0 (5e091af), without its global allocator or assembly.
//! Its SPS limit allows 8K; apply preview limits before decoding any slice.
use rusty_h264_common::{BitReader, YuvFrame, nal::emulation_unprevent};
use rusty_h264_decoder::{Decoder, Pps, Sps};

const MAX_PIXELS: usize = if cfg!(target_pointer_width = "32") {
    864 * 480
} else {
    1280 * 720
};
const MAX_REFS: u32 = 6;
const START: &[u8] = &[0, 0, 0, 1];

pub(super) struct Avc {
    decoder: Decoder,
    sps: Sps,
    pps: Pps,
    length_bytes: usize,
    annex_b: Vec<u8>,
    first: bool,
}

// Never allow a second, unchecked Annex B NAL inside an MP4 NAL.
fn nal<'a>(bytes: &mut &'a [u8], length_bytes: usize) -> Option<&'a [u8]> {
    let size = bytes
        .split_off(..length_bytes)?
        .iter()
        .fold(0usize, |n, b| n << 8 | *b as usize);
    let data = bytes.split_off(..size)?;
    (size >= 2 && data[0] & 0x80 == 0 && !data.windows(3).any(|w| w == [0, 0, 1])).then_some(data)
}

impl Avc {
    pub(super) fn new(config: &[u8], width: usize, height: usize) -> Option<Self> {
        let mut data = config.get(6..)?;
        let length_bytes = usize::from(config[4] & 3) + 1;
        if config[0] != 1 || config[4] & 0xfc != 0xfc || length_bytes == 3 || config[5] != 0xe1 {
            return None;
        }
        let sequence = nal(&mut data, 2)?;
        if sequence[0] & 31 != 7 || *data.split_off_first()? != 1 {
            return None;
        }
        let picture = nal(&mut data, 2)?;
        if picture[0] & 31 != 8 {
            return None;
        }
        let sps = Sps::parse(&emulation_unprevent(&sequence[1..])).ok()?;
        let pps = Pps::parse(&emulation_unprevent(&picture[1..])).ok()?;
        if !matches!(sps.profile_idc, 66 | 77 | 100)
            || config[1] != sps.profile_idc
            || !sps.frame_mbs_only
            || sps.gaps_in_frame_num_allowed
            || sps.seq_parameter_set_id > 31
            || sps.max_num_ref_frames > MAX_REFS
            || !(4..=16).contains(&sps.log2_max_frame_num)
            || (sps.pic_order_cnt_type == 0 && !(4..=16).contains(&sps.log2_max_pic_order_cnt_lsb))
            || !(1..=80).contains(&sps.pic_width_in_mbs)
            || !(1..=80).contains(&sps.pic_height_in_mbs)
            || sps.coded_width() * sps.coded_height() > MAX_PIXELS
            || sps.display_width() != width
            || sps.display_height() != height
            || width == 0
            || height == 0
        {
            return None;
        }
        // Keep the progressive one-access-unit/one-frame decoder path.
        if pps.seq_parameter_set_id != sps.seq_parameter_set_id
            || pps.pic_parameter_set_id > 255
            || !(0..=51).contains(&pps.pic_init_qp)
            || !(-12..=12).contains(&pps.chroma_qp_index_offset)
            || !(1..=16).contains(&pps.num_ref_idx_l0_default)
            || !(1..=16).contains(&pps.num_ref_idx_l1_default)
            || pps.redundant_pic_cnt_present_flag
            || !matches!(pps.weighted_bipred_idc, 0 | 2)
            || pps.second_chroma_qp_index_offset != pps.chroma_qp_index_offset
        {
            return None;
        }
        let mut decoder = Decoder::new();
        let annex_b = [START, sequence, START, picture].concat();
        decoder.decode(&annex_b).ok()?;
        Some(Self {
            decoder,
            sps,
            pps,
            length_bytes,
            annex_b,
            first: true,
        })
    }

    pub(super) fn decode(&mut self, mut packet: &[u8]) -> Option<YuvFrame> {
        self.annex_b.clear();
        let mut previous = None;
        for _ in 0..64 {
            if packet.is_empty() {
                break;
            }
            let data = nal(&mut packet, self.length_bytes)?;
            let kind = data[0] & 31;
            match kind {
                6 | 9 | 12 => continue, // SEI, delimiter, padding
                1 | 5 if !self.first || kind == 5 => (),
                _ => return None, // especially in-band SPS/PPS changes
            }
            let first_mb = self.slice_header(&data[1..], kind == 5)?;
            if !previous.map_or(first_mb == 0, |mb| first_mb > mb) {
                return None;
            }
            previous = Some(first_mb);
            self.annex_b.extend_from_slice(START);
            self.annex_b.extend_from_slice(data);
        }
        if !packet.is_empty() || previous.is_none() {
            return None;
        }
        self.first = false;
        self.decoder.decode(&self.annex_b).ok()?
    }

    // In 0.19.0 parse_pred_weight_table reserves from slice overrides before
    // reading the weights. Bound both lists, not just the defaults in the PPS.
    fn slice_header(&self, data: &[u8], idr: bool) -> Option<u32> {
        let rbsp = emulation_unprevent(data);
        let mut bits = BitReader::new(&rbsp);
        let first = bits.read_ue().ok()?;
        let kind = bits.read_ue().ok()?;
        if first as usize >= self.sps.pic_width_in_mbs * self.sps.pic_height_in_mbs
            || kind > 9
            || (idr && kind % 5 != 2)
            || bits.read_ue().ok()? != self.pps.pic_parameter_set_id
        {
            return None;
        }
        if kind % 5 == 2 {
            return Some(first);
        }
        if kind % 5 > 1 {
            return None;
        }
        bits.read_bits(self.sps.log2_max_frame_num).ok()?;
        match self.sps.pic_order_cnt_type {
            0 => {
                bits.read_bits(self.sps.log2_max_pic_order_cnt_lsb).ok()?;
                if self.pps.bottom_field_pic_order_present {
                    bits.read_se().ok()?;
                }
            }
            1 if !self.sps.delta_pic_order_always_zero => {
                bits.read_se().ok()?;
                if self.pps.bottom_field_pic_order_present {
                    bits.read_se().ok()?;
                }
            }
            _ => (),
        }
        let b = kind % 5 == 1;
        if b {
            bits.read_bit().ok()?;
        }
        if bits.read_bit().ok()?
            && (bits.read_ue().ok()? >= 16 || (b && bits.read_ue().ok()? >= 16))
        {
            return None;
        }
        Some(first)
    }

    pub(super) fn recycle(&mut self, frame: YuvFrame) {
        self.decoder.recycle_frame(frame);
    }
}
