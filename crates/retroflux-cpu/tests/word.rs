use retroflux_cpu::Word;

#[test]
fn boundary_cases_keep_guest_order_and_allow_empty_sets() {
    use retroflux_cpu::operand_cases;
    let values = [0x8000_u16, 7];
    let cases: Vec<_> = operand_cases(values, [1, 0]).collect();
    assert_eq!(cases.len(), 8);
    assert_eq!(cases[0], (0x8000, 0x8000, 1));
    assert_eq!(cases[3], (0x8000, 7, 0));
    assert_eq!(cases[4], (7, 0x8000, 1));
    assert_eq!(cases[7], (7, 7, 0));
    assert_eq!(operand_cases(0..0, [true]).next(), None);
    assert_eq!(operand_cases(values, [false; 0]).next(), None);
}

#[test]
fn byte_sums_distinguish_carry_from_signed_overflow() {
    for a in 0..=u8::MAX {
        for b in 0..=u8::MAX {
            let wide = u16::from(a) + u16::from(b);
            let signed = i16::from(a as i8) + i16::from(b as i8);
            assert_eq!(a.carry_out(&b, 0xff), wide > 255);
            assert_eq!(a.carry_out(&b, 15), (a & 15) + (b & 15) > 15);
            assert_eq!(
                a.overflowing_signed_add(b),
                (wide as u8, !(-128..=127).contains(&signed))
            );
        }
    }
}

#[test]
fn byte_differences_distinguish_borrow_from_signed_overflow() {
    for a in 0..=u8::MAX {
        for b in 0..=u8::MAX {
            let signed = i16::from(a as i8) - i16::from(b as i8);
            assert_eq!(
                a.overflowing_signed_sub(b),
                (signed as u8, i8::try_from(signed).is_err())
            );
        }
    }
}

#[test]
fn carry_and_borrow_include_the_input_even_at_both_boundaries() {
    for a in 0..=u8::MAX {
        for b in 0..=u8::MAX {
            for c in [false, true] {
                let expected = |sign: i32| {
                    let wide = i32::from(a) + sign * (i32::from(b) + i32::from(c));
                    let low = i32::from(a % 16) + sign * (i32::from(b % 16) + i32::from(c));
                    (
                        wide as u8,
                        !(0..16).contains(&low),
                        !(0..256).contains(&wide),
                    )
                };
                assert_eq!(a.add_with_carry(b, c, 15), expected(1));
                assert_eq!(a.sub_with_borrow(b, c, 15), expected(-1));
                let sum = a.add_flags(b, c, 15);
                let diff = a.sub_flags(b, c, 15);
                assert_eq!((sum.value, sum.low_carry, sum.carry), expected(1));
                assert_eq!((diff.value, diff.low_borrow, diff.borrow), expected(-1));
                let lhs = i16::from(a as i8);
                let rhs = i16::from(b as i8) + i16::from(c);
                assert_eq!(sum.overflow, i8::try_from(lhs + rhs).is_err());
                assert_eq!(diff.overflow, i8::try_from(lhs - rhs).is_err());
            }
        }
    }
    assert_eq!(
        0u32.sub_with_borrow(u32::MAX, true, 0xffff),
        (0, true, true)
    );
    assert_eq!(
        u32::MAX.add_with_carry(u32::MAX, true, 0xffff),
        (u32::MAX, true, true)
    );
}

fn mix<W: Word>(a: W, b: W, amount: u32) -> W {
    a.wrapping_sub(b).rotate_left(amount).wrapping_shl(amount)
}

#[test]
fn shift_counts_wrap_at_the_operand_width() {
    assert_eq!(mix(0u8, 1, 9), 0xfe);
    assert_eq!(mix(1u16, 2, 17), 0xfffe);
    assert_eq!(mix(0x8000_0000u32, 0, 33), 2);
    assert_eq!(mix(0x8001u16, 1, 16), 0x8000);
}

#[cfg(feature = "record")]
mod recorded {
    use super::*;
    use retroflux_cpu::record::Expr;

    #[test]
    fn status_bits_rebind_and_wrap_at_the_input_width() {
        for index in (0..64).chain([u32::MAX]) {
            let byte = Expr::<u8, _>::Input(()).wrapping_bit(index);
            let word = Expr::<u16, _>::Input(()).wrapping_bit(index);
            let long = Expr::<u32, _>::Input(()).wrapping_bit(index);
            for bit in 0..32 {
                let value = 1u32 << bit;
                assert_eq!(byte.eval(|_| value as u8), bit == index % 8);
                assert_eq!(word.eval(|_| value as u16), bit == index % 16);
                assert_eq!(long.eval(|_| value), bit == index % 32);
            }
        }
    }

    #[test]
    fn signed_subtraction_rebinds_at_both_limits() {
        let (value, overflow) = Expr::<u32, _>::Input(0).overflowing_signed_sub(Expr::Input(1));
        for ([a, b], expected) in [
            ([0x8000_0000, 1], (0x7fff_ffff, true)),
            ([0x7fff_ffff, u32::MAX], (0x8000_0000, true)),
            ([0, 1], (u32::MAX, false)),
            ([0x8000_0000, 0x8000_0000], (0, false)),
            ([0x8000, 1], (0x7fff, false)),
        ] {
            let read = |i: usize| [a, b][i];
            assert_eq!(a.overflowing_signed_sub(b), expected);
            assert_eq!((value.eval(read), overflow.eval(read)), expected);
        }
    }

    #[test]
    fn no_borrow_carry_inverts_at_both_status_boundaries() {
        fn subtract<W: Word<Bits = u32> + Clone>(lhs: W, rhs: W, carry: W::Flag) -> (W, W::Flag) {
            let diff = lhs.sub_flags(rhs, !carry, 0);
            (diff.value, !diff.borrow)
        }

        let carry = Expr::Input(2).wrapping_bit(29);
        let (value, carry_out) = subtract(Expr::Input(0), Expr::Input(1), carry);
        for ([a, b, status], expected) in [
            ([5, 5, 1 << 29], (0, true)),
            ([5, 5, 0], (u32::MAX, false)),
            ([0, u32::MAX, 0], (0, false)),
            ([6, 5, 0], (0, true)),
        ] {
            let read = |i: usize| [a, b, status][i];
            assert_eq!(subtract(a, b, status != 0), expected);
            assert_eq!((value.eval(read), carry_out.eval(read)), expected);
        }
    }

    #[test]
    fn signed_overflow_tracks_the_live_incoming_bit() {
        let input = Expr::Input(0).high_bit();
        let sum = Expr::constant(0x7fff_u16).add_flags(Expr::constant(0), input.clone(), 0);
        let diff = Expr::constant(0x8000_u16).sub_flags(Expr::constant(0), input, 0);
        for bit in [false, true] {
            let read = |_| u16::from(bit) << 15;
            assert_eq!(sum.overflow.eval(read), bit);
            assert_eq!(diff.overflow.eval(read), bit);
            assert!(!sum.carry.eval(read));
            assert!(!diff.borrow.eval(read));
        }
    }

    #[test]
    fn recorded_overflow_reads_each_operand_and_incoming_bit_once() {
        let lhs = Expr::<u8, _>::Input(0).wrapping_add(Expr::constant(1));
        let rhs = Expr::Input(1);
        let input = Expr::Input(2).wrapping_bit(0);
        let sum = lhs.clone().add_flags(rhs.clone(), input.clone(), 15);
        let diff = lhs.sub_flags(rhs, input, 15);
        for values in [[126, 0, 1], [127, 0, 1], [126, 0, 0], [127, 0, 0]] {
            let [a, b, c] = values;
            let lhs = i16::from(a.wrapping_add(1) as i8);
            let rhs = i16::from(b as i8) + i16::from(c);
            for (flag, wide) in [(&sum.overflow, lhs + rhs), (&diff.overflow, lhs - rhs)] {
                let reads = [const { core::cell::Cell::new(0) }; 3];
                let overflow = flag.eval(|i: usize| {
                    reads[i].set(reads[i].get() + 1);
                    values[i]
                });
                assert_eq!(overflow, i8::try_from(wide).is_err());
                assert_eq!(reads.map(core::cell::Cell::into_inner), [1, 1, 1]);
            }
        }
    }

    #[test]
    fn carry_chain_retains_one_operation_per_digit() {
        use retroflux_cpu::record::Flag;
        let mut carry = Flag::Constant(true);
        for _ in 0..32 {
            let (sum, low, full) = Expr::Input(()).add_with_carry(Expr::constant(0u8), carry, 15);
            let (Expr::Chain(value), Flag::Low(masked), Flag::Full(all)) = (&sum, &low, &full)
            else {
                panic!("missing carry operation");
            };
            assert!(core::ptr::eq(&**value, &**masked));
            assert!(core::ptr::eq(&**value, &**all));
            carry = full;
        }
        let reads = core::cell::Cell::new(0);
        assert!(carry.eval(|()| {
            reads.set(reads.get() + 1);
            255
        }));
        assert_eq!(reads.get(), 32);
    }

    #[test]
    fn bitwise_and_chained_predicates_rebind_without_specializing_the_input() {
        let (sum, half, carry) =
            Expr::Input(0).add_with_carry(Expr::Input(1), Expr::Input(2).high_bit(), 0xffu16);
        let (diff, low, borrow) = Expr::Input(1).sub_with_borrow(Expr::Input(0), carry, 0xff);
        let masked = ((sum & Expr::constant(0xff)) ^ diff) | Expr::constant(1);
        for (regs, expected) in [
            ([0xffff, 0, 0x8000], (true, true, true, 1)),
            ([0x00ff, 1, 0], (true, true, true, 0xff03)),
            ([3, 8, 0], (false, false, false, 15)),
        ] {
            let read = |i: usize| regs[i];
            assert_eq!(
                (
                    half.eval(read),
                    low.eval(read),
                    borrow.eval(read),
                    masked.eval(read)
                ),
                expected
            );
        }
        assert!(!retroflux_cpu::record::Flag::<u8, ()>::from(false).eval(|_| unreachable!()));
    }

    #[test]
    fn composite_expression_rebinds_without_reordering_subtraction() {
        let result = mix(Expr::Input(0), Expr::Input(1), 17).wrapping_add(Expr::constant(2u16));
        let zero = result.is_zero();
        let high = result.high_bit();
        for (regs, expected) in [([0, 1], 0), ([1, 0], 6), ([0x2000, 0], 0x8002)] {
            let read = |index: usize| regs[index];
            assert_eq!(result.eval(read), expected);
            assert_eq!(zero.eval(read), expected == 0);
            assert_eq!(high.eval(read), expected >= 0x8000);
        }
    }

    #[test]
    fn flags_use_the_same_input_snapshot_as_the_wrapped_sum() {
        let a = Expr::Input(0);
        let b = Expr::Input(1);
        let carry = a.carry_out(&b, u32::MAX);
        let (sum, overflow) = a.overflowing_signed_add(b);
        for (regs, expected, c, v) in [
            ([0x7fff_ffff, 1], 0x8000_0000, false, true),
            ([0x8000_0000, u32::MAX], 0x7fff_ffff, true, true),
            ([u32::MAX, 1], 0, true, false),
            ([0, 0], 0, false, false),
        ] {
            let read = |index: usize| regs[index];
            assert_eq!(sum.eval(read), expected);
            assert_eq!(carry.eval(read), c);
            assert_eq!(overflow.eval(read), v);
        }
    }
}
