use retroflux_cpu::decoder;

#[decoder(8, identify = identify)]
fn classify(byte: u8) -> Option<usize> {
    match byte {
        Exact("0000 0000") => Some(0),
        Prefix("010 index:r5") => Some(index),
        Sparse("1 .. index:r3 10") => Some(index),
        _ => None,
    }
}

#[test]
fn names_and_execution_agree_across_the_whole_byte_space() {
    for byte in 0..=255 {
        let expected = match byte {
            0 => (Some("Exact"), Some(0)),
            64..=95 => (Some("Prefix"), Some(usize::from(byte - 64))),
            _ if byte & 0x83 == 0x82 => (Some("Sparse"), Some(usize::from(byte >> 2 & 7))),
            _ => (None, None),
        };
        assert_eq!((identify(byte), classify(byte)), expected, "{byte:#x}");
    }
}

#[test]
fn specialized_bytes_keep_fields_effects_and_holes() {
    #[decoder(8, specialize, identify = name)]
    fn run(byte: u8, writes: &mut [u32; 4]) -> Result<u8, u8> {
        match byte {
            Exact("00000000") => Ok(0),
            Store("1 dst:r2 . value:s3 bit:u1") => {
                writes[dst] = value.wrapping_add(bit);
                Ok(byte)
            }
            _ => Err(byte),
        }
    }

    for byte in 0..=255 {
        let mut writes = [100; 4];
        let mut expected = writes;
        let (row, result) = match byte {
            0 => (Some("Exact"), Ok(0)),
            1..=127 => (None, Err(byte)),
            _ => {
                let value = ((byte << 4) as i8 >> 5) as u32;
                expected[usize::from(byte >> 5 & 3)] = value.wrapping_add(u32::from(byte & 1));
                (Some("Store"), Ok(byte))
            }
        };
        assert_eq!(name(byte), row);
        assert_eq!(run(byte, &mut writes), result);
        assert_eq!(writes, expected, "{byte:#x}");
    }
}

#[test]
fn specialization_keeps_the_original_opcode_binding() {
    #[decoder(8, specialize)]
    fn decode(mut op: u8) -> u8 {
        let original = &op;
        match op {
            Pair("0000000 bit:b1") => {
                assert!(core::ptr::eq(original, &op));
                op += bit;
                op
            }
            _ => *original,
        }
    }
    assert_eq!(decode(1), 2);
    assert_eq!(decode(2), 2);
}

#[test]
fn byte_selectors_and_boolean_fields_preserve_every_bit() {
    #[decoder(8, specialize, identify = family)]
    fn specialized(op: u8) -> (bool, u8, bool) {
        match op {
            Both("high:bool mid:b6 low:bool") => (high, mid, low),
            _ => unreachable!(),
        }
    }
    retroflux_cpu::assert_byte_map!(family);

    #[decoder(16)]
    fn direct(op: u16) -> (u8, bool) {
        match op {
            Upper("v:b8 ....... flag:bool") => (v, flag),
            _ => unreachable!(),
        }
    }

    for byte in 0..=255 {
        let expected = (byte >= 128, byte >> 1 & 63, byte & 1 != 0);
        assert_eq!(specialized(byte), expected);
        assert_eq!(direct(u16::from_be_bytes([byte, byte])), (byte, expected.2));
    }
}

#[test]
fn byte_cases_cover_each_flag_for_every_pair_in_order() {
    let mut cases = retroflux_cpu::byte_cases([0x00, 0xf0]);
    for lhs in 0..=255 {
        for rhs in 0..=255 {
            assert_eq!(cases.next(), Some((lhs, rhs, 0)));
            assert_eq!(cases.next(), Some((lhs, rhs, 0xf0)));
        }
    }
    assert_eq!(cases.next(), None);
    assert_eq!(retroflux_cpu::byte_cases::<u8, 0>([]).next(), None);
}

#[test]
fn complete_maps_mix_literal_opcodes_and_noncontiguous_fields() {
    #[decoder(8, specialize, identify = row)]
    fn dispatch(op: u8) -> u8 {
        match op {
            Even(".......0") => 0,
            OddLow("0......1") => 1,
            OddHigh("1......1") => 2,
        }
    }
    for op in 0..=255 {
        assert!(row(op).is_some());
        assert_eq!(dispatch(op), if op & 1 == 0 { 0 } else { 1 + (op >> 7) });
    }

    #[decoder(16, identify = label)]
    fn fixed(op: u16) -> u16 {
        match op {
            Nop(0x4e71) => 4,
            _ => 0,
        }
    }
    assert_eq!(fixed(0x4e71), 4);
    assert_eq!(label(0x4e71), Some("Nop"));
    assert_eq!(fixed(0x4e72), 0);

    #[decoder(32)]
    fn all(op: u32) -> bool {
        match op {
            Low("0 ........ ........ ........ .......") => false,
            High("1 ........ ........ ........ .......") => true,
        }
    }
    assert!(all(u32::MAX));
    assert!(!all(0));
}

#[test]
fn grouped_dispatch_keeps_full_operands_and_noncontiguous_masks() {
    #[decoder(16, group = 2, identify = label)]
    const fn decode(word: u16) -> u32 {
        match word {
            First("00 n:u14") => n,
            Second("01 n:u14") => n + 1,
            Even("10 . 0 n:u12") => n + 2,
            Odd("10 . 1 n:u12") => n + 3,
            Last("11 n:u14") => n + 4,
        }
    }
    for word in 0..=u16::MAX {
        let n = u32::from(word);
        let (name, expected) = match n >> 14 {
            0 => ("First", n),
            1 => ("Second", (n & 0x3fff) + 1),
            2 if n & 0x1000 == 0 => ("Even", (n & 0xfff) + 2),
            2 => ("Odd", (n & 0xfff) + 3),
            _ => ("Last", (n & 0x3fff) + 4),
        };
        assert_eq!(decode(word), expected);
        assert_eq!(label(word), Some(name));
    }
}

#[test]
fn middle_selectors_keep_outer_fields_and_fallback_words() {
    #[decoder(16, identify = row)]
    const fn decode(word: u16) -> u16 {
        match word {
            Family("top:u4 0... low:u8") => (top << 8 | low) as u16,
            Split(".... 1.01 ........") => word.rotate_left(4),
            Exact(".... 1010 ........") => 0,
            _ => word,
        }
    }
    for word in 0..=u16::MAX {
        let expected = match (word >> 8) & 15 {
            0..=7 => (Some("Family"), (word >> 12) << 8 | (word & 255)),
            9 | 13 => (Some("Split"), word.rotate_left(4)),
            10 => (Some("Exact"), 0),
            _ => (None, word),
        };
        assert_eq!((row(word), decode(word)), expected, "{word:#x}");
    }
}

#[test]
fn generated_locals_are_hygienic() {
    #[decoder(8)]
    const fn nibbles(byte: u8) -> (u32, u32) {
        match byte {
            Split("__retroflux_word:u4 low:u4") => (__retroflux_word, low),
        }
    }
    const PARTS: (u32, u32) = nibbles(0xa5);
    assert_eq!(PARTS, (10, 5));
}

#[test]
fn guest_type_aliases_cannot_change_sign_extension() {
    use core::primitive::i64 as i32;

    #[decoder(8)]
    const fn offset(op: u8) -> i32 {
        match op {
            Branch("delta:s8") => delta as i32,
        }
    }

    for byte in 0..=u8::MAX {
        assert_eq!(offset(byte), i64::from(byte as i8 as u32));
    }
}

#[test]
fn byte_map_check_uses_the_decoder_width_not_a_guest_alias() {
    use core::primitive::u16 as u8;

    #[decoder(8, identify = row)]
    const fn widen(op: core::primitive::u8) -> u8 {
        match op {
            Widen("value:b8") => value as u8,
        }
    }

    retroflux_cpu::assert_byte_map!(row);
    assert_eq!(widen(255), 255);
}

#[decoder(16)]
fn split(word: u16) -> (usize, u32, u32) {
    match word {
        Extract("1 reg:r3 offset:s8 count:u4") => (reg, offset, count),
        _ => (0, 0, 0),
    }
}

#[test]
fn fields_keep_their_width_and_signedness() {
    assert_eq!(split(0xfffa), (7, u32::MAX, 10));
    assert_eq!(split(0x8800), (0, (-128_i32) as u32, 0));
    assert_eq!(split(0xd7ff), (5, 127, 15));
}

#[decoder(32, identify = name)]
fn execute(word: u32, total: &mut u32) -> Result<(), u32> {
    let before = *total;
    match word {
        Accumulate("1 value:u30 0") => {
            *total = before.checked_add(value).ok_or(word)?;
            Ok(())
        }
        _ => Err(word),
    }
}

#[test]
fn identification_does_not_execute_the_handler() {
    const NAME: Option<&str> = name(0x8000_0002);
    assert_eq!(NAME, Some("Accumulate"));
    let mut total = u32::MAX - 1;
    assert_eq!(execute(0x8000_0002, &mut total), Ok(()));
    assert_eq!(execute(0xffff_fffe, &mut total), Err(0xffff_fffe));
    assert_eq!(execute(1, &mut total), Err(1));
    assert_eq!(total, u32::MAX);
}
