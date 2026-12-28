//! Accesses close to each other, which a host can check together.

use super::*;

// Around what matters: both ends of the memory and of its repetitions, code,
// the other region, nothing, and what the board refuses.
fn base(r: &mut Random) -> u32 {
    let around = [
        0,
        RAM,
        RAM / 2,
        0x0080_0000,
        0x8000_0000,
        SOURCE.start,
        SOURCE.end + 0x100,
        SCRATCH,
        DEVICE,
        FORBIDDEN,
    ][r.below(10) as usize];
    let odd = if r.below(8) == 0 { r.below(4) } else { 0 };
    around
        .wrapping_add(r.below(160) * 4)
        .wrapping_sub(320)
        .wrapping_add(odd)
}

fn block(r: &mut Random, builder: &Builder) {
    let mut values = vec![builder.get(3)];
    let mut bases = [builder.get(1), builder.get(2)];
    let reach = [40, 160, 600][r.below(3) as usize];
    let stores = r.below(3);
    let length = 2 + r.below(40);
    for at in 1..=length {
        let which = r.below(2) as usize;
        let value = values[r.below(values.len() as u32) as usize];
        let width = [Width::Byte, Width::Half, Width::Word, Width::Word][r.below(4) as usize];
        let adds = (r.below(reach) & !(width.bytes() - 1)).wrapping_sub(reach / 8 * 4);
        let address = bases[which].wrapping_add(Sym::Imm(adds));
        let rounds = at % 7 == 0;
        let region = u8::from(r.below(4) == 0);
        let access = || Access {
            extra: (at % 3 != 0).then_some([1, 3]),
            retry: Some(builder.retry(rounds, 0x2000 + at * 4, at, Some((9, value)))),
            ..access(width, Some(region), at)
        };
        // Known to be in the region, in the other, or in neither.
        let known = [0x40, SCRATCH + 8, DEVICE + 0x10][r.below(3) as usize];
        match r.below(18) {
            16 => values.push(builder.load(Sym::Imm(known), false, access())),
            17 => builder.store(Sym::Imm(known), value, access()),
            0 => values.push(builder.call(1, value, at)),
            1 => builder.prefetch(2, address, at),
            2 => builder.exit_if(value.equals(Sym::Imm(0)), 0x1000 + at * 4, at, None),
            3 => builder.set(4 + which, value),
            4 => bases[which] = address,
            5 => values.push(value.wrapping_add(address)),
            n if n % 3 < stores => builder.store(address, value, access()),
            _ => values.push(builder.load(address, r.below(2) == 0, access())),
        }
    }
    // More than there are registers, now and then.
    let kept = if r.below(4) == 0 { values.len() } else { 3 };
    for (i, &value) in values.iter().rev().take(kept).enumerate() {
        builder.set(10 + i, value);
    }
    builder.set(1, bases[0]);
    builder.exit(Sym::Imm(0x200), length + 1, None);
}

#[test]
fn accesses_close_to_each_other_do_what_each_does_alone() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    for round in 1..=20_000u64 {
        let r = Random(round.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut listing = String::new();
        // Going through the operations checks each access by itself. Generated
        // code knows from that what misses, or else nothing.
        let mut run = |patience, times| {
            compiler.set_patience(after(patience));
            let mut r = r.clone();
            let mut board = Board::new(&mut r);
            let bases = [base(&mut r), base(&mut r)];
            compiler.clear(&mut board.map);
            let mut left = Vec::new();
            for _ in 0..times {
                board.registers[1..3].copy_from_slice(&bases);
                let at = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
                    builder.source(SOURCE.start, SOURCE.end);
                    block(&mut r, builder);
                    listing = format!("round {round} {bases:x?}\n{builder:?}");
                });
                left.push((at.pc, at.now));
            }
            (left, board)
        };
        for (patience, times) in [(0, 1), (1, 2)] {
            let (expected, actual) = (run(9, times), run(patience, times));
            assert_eq!(actual.0, expected.0, "{listing}");
            assert_eq!(actual.1.registers, expected.1.registers, "{listing}");
            assert_eq!(actual.1.seen, expected.1.seen, "{listing}");
            assert!(actual.1.ram == expected.1.ram, "{listing}");
            assert!(actual.1.scratch == expected.1.scratch, "{listing}");
        }
    }
}

#[test]
fn accesses_past_the_end_of_a_large_region_go_on_at_its_start() {
    const SIZE: u32 = 1 << 25;
    let mut large = layout();
    large.regions[0] = Region {
        mask: 0x7c00_0000,
        size: SIZE,
        ..large.regions[0]
    };
    let Some(mut compiler) = Compiler::new(large) else {
        return;
    };
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    board.ram = vec![0; SIZE as usize];
    board.map = CodeMap::new(SIZE as usize);
    board.ram[8..12].copy_from_slice(&7u32.to_le_bytes());
    board.registers[1] = SIZE - 8;
    compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
        for (slot, adds) in [(2, 0), (3, 16)] {
            let address = builder.get(1).wrapping_add(Sym::Imm(adds));
            let access = Access {
                retry: Some(builder.retry(false, 0x100, 0, None)),
                ..access(Width::Word, Some(0), 0)
            };
            let value = builder.load(address, false, access);
            builder.set(slot, value);
        }
        builder.exit(Sym::Imm(0), 1, None);
    });
    assert_eq!(board.registers[2..4], [0, 7]);
}
