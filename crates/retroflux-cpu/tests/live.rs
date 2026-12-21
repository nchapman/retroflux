use retroflux_cpu::decoder;

#[decoder(32, identify = mnemonic)]
fn issue(word: u32, source: u32) -> Option<u32> {
    match word {
        Add("001001 .......... imm:s16") => Some(source.wrapping_add(imm)),
        Shift("000000 ............... shift:u5 000000") => Some(source << shift),
        Special("11111111111111111111111111111111") => Some(word),
        _ => None,
    }
}

#[test]
fn wide_dispatch_uses_the_fetched_word_and_live_operands() {
    for (word, name, first, second) in [
        (0x243f_ffff, Some("Add"), Some(u32::MAX), Some(1)),
        (0x2422_7fff, Some("Add"), Some(32767), Some(32769)),
        (0x0022_07c0, Some("Shift"), Some(0), Some(0)),
        (0x0022_0040, Some("Shift"), Some(0), Some(4)),
        (0xffff_ffff, Some("Special"), Some(u32::MAX), Some(u32::MAX)),
        (0x0022_0041, None, None, None),
    ] {
        assert_eq!(mnemonic(word), name);
        assert_eq!(issue(word, 0), first);
        assert_eq!(issue(word, 2), second);
    }
}

#[test]
fn dispatch_shape_preserves_signed_offsets_and_live_conditions() {
    // Bit 7 groups the map, bit 0 selects the condition within a group.
    macro_rules! branch_map {
        ($name:ident $($options:tt)*) => {
            #[decoder(8 $($options)*)]
            fn $name(op: u8, pc: u32, flag: bool) -> u32 {
                match op {
                    Always("1 offset:s7") => pc.wrapping_add(offset),
                    Clear("0 offset:s6 0") => if !flag { pc.wrapping_add(offset) } else { pc },
                    Set("0 offset:s6 1") => if flag { pc.wrapping_add(offset) } else { pc },
                }
            }
        };
    }
    branch_map!(direct);
    branch_map!(grouped, group = 1);
    branch_map!(specialized, specialize);

    for op in 0..=u8::MAX {
        for (pc, flag) in [(0u32, false), (u32::MAX, true)] {
            let displacement = if op >= 128 {
                (op << 1) as i8 >> 1
            } else if (op & 1 != 0) == flag {
                (op << 1) as i8 >> 2
            } else {
                0
            };
            let expected = pc.wrapping_add_signed(i32::from(displacement));
            for branch in [direct, grouped, specialized] {
                assert_eq!(branch(op, pc, flag), expected, "{op:02x} flag={flag}");
            }
        }
    }
}

#[decoder(8, identify = identify)]
fn apply(slot: u8, writes: &mut usize) -> u8 {
    match slot {
        Increment("10 n:u6") => {
            *writes += 1;
            n as u8
        }
        _ => {
            *writes += 2;
            slot
        }
    }
}

#[test]
fn dispatch_executes_exactly_one_handler_or_fallback() {
    let mut writes = 0;
    for byte in 0..=u8::MAX {
        let before = writes;
        let value = apply(byte, &mut writes);
        if (128..192).contains(&byte) {
            assert_eq!(identify(byte), Some("Increment"));
            assert_eq!((value, writes), (byte - 128, before + 1));
        } else {
            assert_eq!(identify(byte), None);
            assert_eq!((value, writes), (byte, before + 2));
        }
    }
}
