//! Corners that random programs seldom reach. Each test here fails for a
//! mistake that the others let through.

use super::*;
use crate::testing::Random;
use crate::{Flow, Guest, Here, Source, Step, record};

fn words<I: Int + Clone>(r: &mut Random, a: I, b: I, c: I) -> Vec<I> {
    let mask = [0xf, 0xff, 0xffff, 0x7fff_ffff, u32::MAX][r.below(5) as usize];
    let n = r.below(70);
    let mut out = vec![a.rotate_left(n), a.wrapping_shl(n)];
    let f = |x: I::Flag| I::from_flag(x);
    out.push(f(a.carry_out(&b, mask)));
    out.push(f(a.high_bit()));
    out.push(f(a.is_zero()));
    let carry = || match n % 3 {
        0 => c.is_zero(),
        1 => c.less_signed(b),
        _ => !c.equals(a),
    };
    let (v, l, w) = a.add_with_carry(b, carry(), mask);
    out.extend([v, f(l), f(w)]);
    let (v, l, w) = a.sub_with_borrow(b, carry(), mask);
    out.extend([v, f(l), f(w)]);
    let (v, o) = a.overflowing_signed_add(b);
    out.extend([v, f(o)]);
    let (v, o) = a.overflowing_signed_sub(b);
    out.extend([v, f(o)]);
    let s = a.add_flags(b, carry(), mask);
    out.extend([s.value, f(s.low_carry), f(s.carry), f(s.overflow)]);
    let s = a.sub_flags(b, carry(), mask);
    out.extend([s.value, f(s.low_borrow), f(s.borrow), f(s.overflow)]);
    out
}

#[test]
fn operations_on_words_are_those_of_the_interpreter() {
    let Some(mut compiler) = Compiler::new(layout()) else {
        return;
    };
    for round in 1..=6000u64 {
        let mut r = Random::new(round);
        let mut board = Board::new(&mut Random::new(1));
        let v = [r.value(), r.value(), r.value()];
        board.registers[..3].copy_from_slice(&v);
        let known = r.below(8);
        let expected = words(&mut r.clone(), v[0], v[1], v[2]);
        compiler.clear(&mut board.map);
        compiler.set_patience(after(round as u32 & 1));
        compiler.run(&mut board, 0x100, 0, 1, |_, b| {
            let s = [0, 1, 2].map(|i| {
                if known >> i & 1 == 1 && known != 7 {
                    Sym::Imm(v[i])
                } else {
                    b.get(i)
                }
            });
            for (i, x) in words(&mut r, s[0], s[1], s[2]).into_iter().enumerate() {
                b.set(10 + i, x);
            }
            b.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!(
            board.registers[10..10 + expected.len()],
            expected[..],
            "round {round} {v:x?} known {known}"
        );
    }
}

// Random blocks against a random deadline.
#[test]
fn exact_blocks_end_in_time_or_do_not_start() {
    let exact = Layout {
        exact: true,
        ..layout()
    };
    let Some(mut compiler) = Compiler::new(exact) else {
        return;
    };
    let (mut ran, mut finish) = (0, 0);
    for round in 1..=3000u64 {
        let mut r = Random::new(round ^ 0xabc);
        let deadline = u64::from(r.below(120)) + 1;
        let mut expected = Board::new(&mut r.clone());
        let mut actual = Board::new(&mut r);
        let before = actual.registers.clone();
        let mut direct = Direct {
            start: 0,
            board: &mut expected,
            left: None,
        };
        program(&mut r.clone(), &mut direct, None);
        let (pc, cost) = direct.left.unwrap();
        let now = direct.start + u64::from(cost);
        compiler.clear(&mut actual.map);
        compiler.set_patience(after(round as u32 & 1));
        let left = compiler.run(&mut actual, 0x100, 0, deadline, |_, b| {
            b.source(0x100, 0x180);
            program(&mut r, &mut Recording(b), None);
        });
        if left.next == Next::Finish && left.now == 0 {
            finish += 1;
            assert_eq!((left.pc, left.now), (0x100, 0));
            assert_eq!(actual.registers, before);
        } else {
            ran += 1;
            assert!(left.now <= deadline, "round {round} {left:?} {deadline}");
            assert_eq!((left.pc, left.now), (pc, now), "round {round}");
            assert_eq!(actual.registers, expected.registers, "round {round}");
        }
    }
    assert!(ran > 500 && finish > 500, "{ran} ran, {finish} did not");
}

fn both(layout: Layout) -> Vec<Compiler> {
    [0, 1000]
        .into_iter()
        .filter_map(|p| {
            let mut compiler = Compiler::new(layout.clone())?;
            compiler.set_patience(after(p));
            Some(compiler)
        })
        .collect()
}
fn plain(region: Option<u8>) -> Access {
    access(Width::Word, region, 1)
}

#[test]
fn offsets_that_cancel_leave_the_value() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[0] = 1234;
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            builder.set(
                1,
                builder
                    .get(0)
                    .wrapping_add(Sym::Imm(5))
                    .wrapping_add(Sym::Imm(5u32.wrapping_neg())),
            );
            builder.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!(board.registers[1], 1234);
    }
}
#[test]
fn going_back_before_a_call_keeps_what_it_read() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[2] = 1;
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            builder.set(2, Sym::Imm(9));
            let mark = builder.mark();
            builder.call_with(0, Sym::Imm(0), 0, &[2], &[]);
            builder.rewind(mark);
            builder.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!(board.registers[2], 9);
    }
}
struct OneBranch;
impl Guest for OneBranch {
    fn source(&self, pc: u32) -> Source {
        Source::Ram(pc)
    }
    fn translate<'builder>(
        &mut self,
        builder: &'builder Builder,
        here: &Here<'builder>,
    ) -> Step<'builder> {
        let flow = if here.pc == 0x100 {
            let target = builder.get(1);
            builder.set(1, Sym::Imm(0x108));
            Flow::Jump { target, slot: true }
        } else {
            let failed = builder.call_with(0, Sym::Imm(0), here.clock, &[1], &[]);
            here.interpret_if(failed.equals(failed));
            Flow::Next
        };
        Step {
            size: 4,
            cost: 1,
            flow,
        }
    }
}
#[test]
fn a_slot_that_fails_after_a_call_read_registers_undoes_the_branch() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = 0x300;
        let left = compiler.run(&mut board, 0x100, 0, 100, |_, builder| {
            record(&mut OneBranch, builder, 0x100.into(), 8)
        });
        assert_eq!(
            (left.pc, left.next, board.registers[1]),
            (0x100, Next::Interpret, 0x300)
        );
    }
}
#[test]
fn a_block_can_come_from_several_places_in_any_order() {
    for at in [0x200, 0x100, 0x104] {
        for mut compiler in both(layout()) {
            let mut board = Board::new(&mut Random(1));
            let block = |_: &mut Board, builder: &Builder| {
                builder.source(0x200, 0x204);
                builder.source(0x100, 0x108);
                builder.exit(Sym::Imm(0), 1, None);
            };
            compiler.run(&mut board, 0x200, 0, 1, block);
            let recorded = compiler.stats().recorded;
            board.write(0, at, 4, 0);
            assert!(board.map.is_stale(), "{at:#x}");
            compiler.run(&mut board, 0x200, 0, 1, block);
            assert_eq!(compiler.stats().recorded, recorded + 1, "{at:#x}");
        }
    }
}
#[test]
fn a_store_over_any_part_of_its_block_is_refused() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = 0x100;
        let left = compiler.run(&mut board, 0x200, 0, 1, |_, builder| {
            builder.source(0x200, 0x204);
            builder.source(0x100, 0x104);
            let retry = Some(builder.retry(true, 0x200, 0, None));
            builder.store(
                builder.get(1),
                Sym::Imm(1),
                Access {
                    retry,
                    ..plain(Some(0))
                },
            );
            builder.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!((left.pc, left.next), (0x200, Next::Interpret));
    }
}
#[test]
fn each_region_takes_its_own_time() {
    for (address, want) in [(8, 10 + 3), (SCRATCH, 10 + 40)] {
        for mut compiler in both(layout()) {
            let mut board = Board::new(&mut Random(1));
            board.registers[1] = address;
            let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
                builder.set(
                    2,
                    builder.load(
                        builder.get(1),
                        false,
                        Access {
                            extra: Some([3, 40]),
                            ..plain(Some(0))
                        },
                    ),
                );
                builder.exit(Sym::Imm(0), 10, None);
            });
            assert_eq!(left.now, want);
        }
    }
}
struct Dma(Board);
impl Machine for Dma {
    fn parts(&mut self) -> Parts<'_> {
        self.0.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        self.0.write(0, 0x200, 4, 7);
        Some(0)
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        0
    }
}
#[test]
fn a_load_that_changes_code_is_noticed() {
    for mut compiler in both(layout()) {
        let mut machine = Dma(Board::new(&mut Random(1)));
        machine.0.registers[1] = 0x40;
        machine.0.registers[3] = 0;
        let run = |compiler: &mut Compiler, machine: &mut Dma, pc: u32, d: u64| {
            compiler.run(machine, pc, 0, d, |_, builder| {
                builder.source(pc, pc + 4);
                if pc == 0x200 {
                    builder.set(3, builder.get(3).wrapping_add(Sym::Imm(1)));
                    return builder.exit(Sym::Imm(0x100), 1, None);
                }
                builder.set(2, builder.load(builder.get(1), false, plain(Some(0))));
                builder.exit(Sym::Imm(0x200), 1, None);
            })
        };
        run(&mut compiler, &mut machine, 0x200, 1);
        run(&mut compiler, &mut machine, 0x100, 1);
        run(&mut compiler, &mut machine, 0x100, 9); // links them
        machine.0.registers[1] = DEVICE;
        machine.0.registers[3] = 0;
        let left = run(&mut compiler, &mut machine, 0x100, 50);
        assert_eq!((left.pc, left.now, machine.0.registers[3]), (0x200, 1, 0));
    }
}
#[test]
fn a_block_with_only_a_sum_of_products_rounds_as_asked() {
    let mode = FloatMode {
        toward_zero: true,
        flush: true,
    };
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        let v = [0x3eaa_aaab, 0x3f2a_aaab];
        board.registers[..2].copy_from_slice(&v);
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            builder.set(2, builder.dot(mode, &[[builder.get(0), builder.get(1)]]));
            builder.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!(board.registers[2], mode.dot(&[v]));
        assert_usual_arithmetic();
    }
}
#[test]
fn any_number_of_values_can_be_in_use() {
    let wide = Layout {
        slots: 128,
        ..layout()
    };
    let mut generated = 0;
    for n in 2..=128u32 {
        let Some(mut compiler) = Compiler::new(wide.clone()) else {
            return;
        };
        compiler.set_patience(Patience::NONE);
        let mut board = Board::new(&mut Random(1));
        board.registers = (0..132).collect();
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            let v: Vec<_> = (0..n as usize)
                .map(|i| builder.get(i).wrapping_add(Sym::Imm(1000)))
                .collect();
            for i in 0..n as usize {
                builder.set(i, v[n as usize - 1 - i]);
            }
            builder.exit(Sym::Imm(0), 1, None);
        });
        generated += compiler.stats().blocks;
        for i in 0..n {
            assert_eq!(board.registers[i as usize], n - 1 - i + 1000, "{n} values");
        }
    }
    assert!(
        generated > 20 && generated < 127,
        "{generated}: some fit and some do not"
    );
}
#[test]
fn an_access_late_in_a_long_block_has_the_right_time() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = DEVICE;
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            builder.set(
                2,
                builder.load(
                    builder.get(1),
                    false,
                    Access {
                        clock: 0x1_0005,
                        ..plain(Some(0))
                    },
                ),
            );
            builder.exit(Sym::Imm(0), 0x1_0006, None);
        });
        assert_eq!(board.seen[0].0, 0x1_0005);
    }
}
#[test]
fn a_long_block_can_go_to_a_computed_address() {
    for cost in [1, 4095, 4096, 5001, 1_000_001] {
        for mut compiler in both(layout()) {
            let mut board = Board::new(&mut Random(1));
            board.registers[1] = 0x1238;
            let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
                builder.exit(builder.get(1), cost, None)
            });
            assert_eq!((left.pc, left.now), (0x1238, cost.into()));
        }
    }
}
#[test]
fn a_long_exact_block_is_not_entered_through_a_link_too_late() {
    for mut compiler in both(Layout {
        exact: true,
        ..layout()
    }) {
        let mut board = Board::new(&mut Random(1));
        let mut run = |pc: u32, d: u64| {
            compiler.run(&mut board, pc, 0, d, |_, builder| match pc {
                0x100 => builder.exit(Sym::Imm(0x200), 1, None),
                _ => builder.exit(Sym::Imm(0x100), 5001, None),
            })
        };
        run(0x200, 5001);
        run(0x100, 1);
        run(0x100, 6000);
        for d in [2, 906, 1000, 4097, 5001] {
            let left = run(0x100, d);
            assert_eq!(
                (left.pc, left.now, left.next),
                (0x200, 1, Next::Finish),
                "{d}"
            );
        }
    }
}
#[test]
fn blocks_go_on_after_code_memory_was_full() {
    // Blocks that link to each other, in far too little memory for all.
    let Some(code) = crate::memory::Code::new(4096) else {
        return;
    };
    let mut compiler = Compiler::within(code, layout());
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    let (mut pc, mut now, mut sum) = (0x100u32, 0u64, 0u32);
    board.registers[1] = 0;
    while now < 3000 {
        // Change one now and then, which has to be noticed after emptying too.
        if now % 7 == 3 {
            let v = now as u32;
            board.write(0, 0x100 + 4 * (v % 60), 4, v);
        }
        let word = u32::from_le_bytes(board.ram[pc as usize..][..4].try_into().unwrap());
        let left = compiler.run(&mut board, pc, now, now + 1, |machine, builder| {
            builder.source(pc, pc + 4);
            let n = u32::from_le_bytes(machine.ram[pc as usize..][..4].try_into().unwrap());
            builder.set(
                1,
                builder
                    .get(1)
                    .multiply(Sym::Imm(3), false)
                    .0
                    .wrapping_add(Sym::Imm(n)),
            );
            builder.exit(Sym::Imm(0x100 + (pc - 0x100 + 4) % 240), 1, None);
        });
        sum = sum.wrapping_mul(3).wrapping_add(word);
        assert_eq!(board.registers[1], sum, "at {now}");
        (pc, now) = (left.pc, left.now);
    }
    assert!(compiler.stats().emptied > 3);
}

#[test]
fn blocks_reach_each_other_all_over_code_memory() {
    const BLOCKS: u32 = 6000;
    let Some(code) = crate::memory::Code::new(8 << 20) else {
        return;
    };
    let mut compiler = Compiler::within(code, layout());
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    let (mut pc, mut now) = (0, 0);
    board.registers[1] = 0;
    // The first round links them, and the others go through the links.
    for round in 1..=3 {
        let end = u64::from(BLOCKS) * round;
        while now < end {
            let deadline = end.min(now + 5000);
            let left = compiler.run(&mut board, pc, now, deadline, |_, builder| {
                let mut value = builder.get(1).wrapping_add(Sym::Imm(pc));
                for i in 0..40 {
                    value = value.wrapping_add(value.shl(Sym::Imm(i % 5 + 1)));
                }
                // Nothing is there, which generated code finds out elsewhere.
                let seen = builder.load(
                    Sym::Imm(DEVICE) | value & Sym::Imm(0xff),
                    false,
                    plain(Some(0)),
                );
                builder.set(1, value ^ seen);
                builder.exit(Sym::Imm((pc + 4) % (4 * BLOCKS)), 1, None);
            });
            (pc, now) = (left.pc, left.now);
        }
        let mut other = Board::new(&mut Random(1));
        other.registers[1] = 0;
        for at in (0..BLOCKS * round as u32).map(|i| i % BLOCKS * 4) {
            let mut value = other.registers[1].wrapping_add(at);
            for i in 0..40 {
                value = value.wrapping_add(value << (i % 5 + 1));
            }
            other.registers[1] = value ^ other.read(0, DEVICE | value & 0xff, 4);
        }
        assert_eq!(board.registers[1], other.registers[1], "round {round}");
    }
    let stats = compiler.stats();
    assert_eq!((stats.blocks, stats.emptied), (BLOCKS.into(), 0));
}

#[test]
fn exact_deadlines_count_the_slower_region() {
    for mut compiler in both(Layout {
        exact: true,
        ..layout()
    }) {
        for deadline in [12, 13, 49, 50, 51] {
            let mut board = Board::new(&mut Random(1));
            board.registers[1] = SCRATCH;
            let left = compiler.run(&mut board, 0x100, 0, deadline, |_, builder| {
                builder.set(
                    2,
                    builder.load(
                        builder.get(1),
                        false,
                        Access {
                            extra: Some([3, 40]),
                            ..plain(Some(0))
                        },
                    ),
                );
                builder.exit(Sym::Imm(0), 10, None);
            });
            assert!(left.now <= deadline, "{left:?} {deadline}");
        }
    }
}
#[test]
fn the_block_that_did_not_fit_is_watched_too() {
    let Some(code) = crate::memory::Code::new(4096) else {
        return;
    };
    let mut compiler = Compiler::within(code, layout());
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    let mut checked = 0;
    for i in 0..400u32 {
        let pc = 0x100 + 4 * i;
        let before = compiler.stats().emptied;
        compiler.run(&mut board, pc, 0, 1, |_, builder| {
            builder.source(pc, pc + 4);
            builder.set(1, builder.get(2).wrapping_add(Sym::Imm(i)));
            builder.exit(Sym::Imm(0), 1, None);
        });
        if compiler.stats().emptied > before {
            board.write(0, pc, 4, 0);
            assert!(board.map.is_stale(), "{i}");
            checked += 1;
            compiler.run(&mut board, pc, 0, 1, |_, builder| {
                builder.source(pc, pc + 4);
                builder.set(1, Sym::Imm(77));
                builder.exit(Sym::Imm(0), 1, None);
            });
            assert_eq!(board.registers[1], 77);
        }
    }
    assert!(checked > 1);
}
#[test]
fn going_back_forgets_that_a_call_got_registers() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            let mark = builder.mark();
            builder.set(3, Sym::Imm(1));
            builder.call_with(0, Sym::Imm(0), 0, &[], &[3]);
            builder.rewind(mark);
            let retry = Some(builder.retry(true, 0x100, 0, None));
            builder.store(
                builder.get(1),
                Sym::Imm(1),
                Access {
                    retry,
                    ..plain(Some(0))
                },
            );
            assert!(!builder.is_spoiled());
            builder.exit(Sym::Imm(0), 1, None);
        });
    }
}
#[test]
fn going_back_takes_back_a_charge() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = 8;
        let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            let v = builder.load(
                builder.get(1),
                false,
                Access {
                    extra: Some([0, 0]),
                    ..plain(Some(0))
                },
            );
            let mark = builder.mark();
            builder.charge(v, 0, 5);
            builder.rewind(mark);
            builder.set(2, v);
            builder.exit(Sym::Imm(0), 10, None);
        });
        assert_eq!(left.now, 10);
    }
}

#[test]
fn going_back_takes_back_a_delay() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        board.registers[SLOTS] = 0;
        let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            let fetch = builder.fetch(0, 0x1000_0000, 0, 2);
            let mark = builder.mark();
            builder.delay(fetch, 5);
            builder.rewind(mark);
            builder.exit(Sym::Imm(0), 10, None);
        });
        assert_eq!(left.now, 12);
    }
}

#[test]
fn a_branch_that_took_no_time_goes_to_the_interpreter() {
    for mut compiler in both(layout()) {
        let mut board = Board::new(&mut Random(1));
        let left = compiler.run(&mut board, 0x100, 0, 9, |_, builder| {
            builder.exit_if(builder.get(1).equals(builder.get(1)), 0x300, 0, None);
            builder.exit(Sym::Imm(0x400), 5, None);
        });
        assert_eq!((left.pc, left.now, left.next), (0x300, 0, Next::Interpret));
    }
}

// The first region of most guests does not start at zero, nor is its mask a
// run of ones.
#[test]
fn a_region_is_told_from_everything_else() {
    const START: u32 = 0x0c00_0000;
    let mut other = layout();
    other.regions[0] = Region {
        mask: 0x5c00_0000,
        value: START,
        size: RAM,
        holds_code: true,
    };
    let widths = [Width::Byte, Width::Half, Width::Word];
    let calls = [false, true];
    for mut compiler in both(other) {
        for (bit, width, picky, called) in (0..33).flat_map(|bit| {
            widths.into_iter().flat_map(move |width| {
                calls
                    .into_iter()
                    .flat_map(move |picky| calls.map(|called| (bit, width, picky, called)))
            })
        }) {
            let address = START ^ 1u32.checked_shl(bit).unwrap_or(0);
            let mut board = Board::new(&mut Random(1));
            board.registers[1] = address;
            board.ram.fill(0x5a);
            compiler.clear(&mut board.map);
            let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
                let at = builder.get(1);
                // Whatever the check relies on has to survive this.
                if called {
                    builder.call(0, Sym::Imm(0), 0);
                }
                let access = Access {
                    retry: picky.then(|| builder.retry(false, 0x300, 1, None)),
                    ..access(width, Some(0), 1)
                };
                builder.set(2, builder.load(at, false, access));
                builder.prefetch(9, at, 1);
                builder.exit(Sym::Imm(0x200), 1, None);
            });
            let case = format!("{address:#x} {width:?} {picky} {called}");
            let odd = address & (width.bytes() - 1) != 0;
            let inside = address & 0x5c00_0000 == START;
            if picky && odd {
                assert_eq!(left.pc, 0x300, "{case}");
                continue;
            }
            assert_eq!(left.pc, 0x200, "{case}");
            let value = 0x5a5a_5a5a & (u32::MAX >> (32 - width.bytes() * 8));
            assert_eq!(board.registers[2] == value, inside, "{case}");
            let asked = board.seen.iter().filter(|seen| seen.1 == 9).count();
            let near = inside && address.is_multiple_of(4);
            assert_eq!(asked, usize::from(!near), "{case}");
        }
    }
}

#[test]
fn short_recordings_with_many_sources_are_not_kept_as_spares() {
    let Some(mut compiler) = Compiler::new(layout()) else {
        return;
    };
    compiler.set_patience(after(u32::MAX));
    let mut board = Board::new(&mut Random(1));
    compiler.run(&mut board, 0, 0, 1, |_, builder| {
        // Disjoint ranges cannot be merged, even though this needs just one op.
        for word in 0..1024 {
            builder.source(8 * word, 8 * word + 4);
        }
        builder.exit(Sym::Imm(0), 1, None);
    });
    assert!(compiler.room() > 0);
    compiler.clear(&mut board.map);
    assert_eq!(compiler.room(), 0);
}

#[test]
fn recordings_do_not_keep_the_memory_of_the_longest() {
    let Some(mut compiler) = Compiler::new(layout()) else {
        return;
    };
    compiler.set_patience(after(u32::MAX));
    let mut board = Board::new(&mut Random(1));
    let mut r = Random(1);
    let mut first = None;
    for _ in 0..30 {
        for block in 0..1000 {
            let length = if r.below(50) == 0 { 1000 } else { 20 };
            compiler.run(&mut board, 4 * block, 0, 1, |_, builder| {
                for _ in 0..length {
                    builder.set(1, builder.get(1).multiply(builder.get(2), false).0);
                }
                builder.exit(Sym::Imm(0), 1, None);
            });
        }
        let room = compiler.room();
        assert!(room < 3 * *first.get_or_insert(room), "{room} operations");
        compiler.clear(&mut board.map);
    }
}
