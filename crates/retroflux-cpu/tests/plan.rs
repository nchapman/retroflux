use retroflux_cpu::decoder;

#[decoder(32, plan = Plan, identify = mnemonic)]
fn issue(plan: Plan, source: u32) -> Option<u32> {
    match plan {
        Add("001001 .......... imm:s16") => Some(source.wrapping_add(imm)),
        Shift("000000 ............... shift:u5 000000") => Some(source << shift),
        Special("11111111111111111111111111111111") => Some(plan.word()),
        _ => None,
    }
}

#[test]
fn plans_retain_the_entire_fetched_word_but_not_operands() {
    assert_eq!(size_of::<Plan>(), 8);
    for (word, name, first, second) in [
        (0x243f_ffff, Some("Add"), Some(u32::MAX), Some(1)),
        (0x2422_7fff, Some("Add"), Some(32767), Some(32769)),
        (0x0022_07c0, Some("Shift"), Some(0), Some(0)),
        (0x0022_0040, Some("Shift"), Some(0), Some(4)),
        (0xffff_ffff, Some("Special"), Some(u32::MAX), Some(u32::MAX)),
        (0x0022_0041, None, None, None),
    ] {
        let plan = Plan::decode(word);
        assert_eq!(plan.word(), word);
        assert_eq!(mnemonic(word), name);
        assert_eq!(issue(plan, 0), first);
        assert_eq!(issue(plan, 2), second);
    }
}

#[decoder(8, plan = Byte)]
fn apply(slot: Byte, writes: &mut usize) -> u8 {
    match slot {
        Increment("10 n:u6") => {
            *writes += 1;
            n as u8
        }
        _ => {
            *writes += 2;
            slot.word()
        }
    }
}

#[test]
fn decoding_never_executes_the_handler_or_fallback() {
    let mut writes = 0;
    for byte in 0..=u8::MAX {
        let plan = Byte::decode(byte);
        let before = writes;
        let value = apply(plan, &mut writes);
        if (128..192).contains(&byte) {
            assert_eq!((value, writes), (byte - 128, before + 1));
        } else {
            assert_eq!((value, writes), (byte, before + 2));
        }
    }
}
