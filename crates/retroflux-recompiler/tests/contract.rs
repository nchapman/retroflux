//! What a core can rely on, however strange its machine is.

use retroflux_recompiler::testing::{Lockstep, Subject, shrink};
use retroflux_recompiler::*;

const SIZE: usize = 1 << 20;
const DEVICE: u32 = 0x9000_0000;
const START: u32 = 0x100;

/// What the device does when it is written to.
#[derive(Clone, Copy)]
enum Device {
    Nothing,
    Overwrite([u32; 2]),
    Stop,
    Shrink,
}

struct Board {
    regs: Vec<u32>,
    ram: Vec<u8>,
    map: CodeMap,
    device: Device,
}

impl Board {
    fn new(device: Device) -> Self {
        Self {
            regs: vec![0; 8],
            ram: vec![0; SIZE],
            map: CodeMap::new(SIZE),
            device,
        }
    }
}

impl Machine for Board {
    fn parts(&mut self) -> Parts<'_> {
        Parts {
            registers: &mut self.regs,
            regions: [&mut self.ram, &mut []],
            code_map: &mut self.map,
        }
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        None
    }
    fn store(&mut self, clock: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        match self.device {
            Device::Nothing => {}
            Device::Overwrite(words) => words.map(|at| self.map.wrote(at)).into_iter().collect(),
            Device::Stop => clock.stop(),
            Device::Shrink => {
                self.ram.truncate(SIZE / 2);
                self.ram.shrink_to_fit();
            }
        }
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        self.regs[3] = 77;
        1
    }
}

fn layout(exact: bool) -> Layout {
    Layout {
        slots: 8,
        lines: 0,
        shortest: 4,
        exact,
        burst: None,
        regions: vec![Region {
            mask: !(SIZE as u32 - 1),
            value: 0,
            size: SIZE as u32,
            holds_code: true,
        }],
    }
}

// One that walks what was recorded, and one that generates code at once.
fn compilers(exact: bool) -> impl Iterator<Item = Compiler> {
    let recorded = Patience {
        least: u32::MAX,
        most: u32::MAX,
        cycles: 1,
    };
    [recorded, Patience::NONE]
        .into_iter()
        .filter_map(move |patience| {
            let mut compiler = Compiler::new(layout(exact))?;
            compiler.set_patience(patience);
            Some(compiler)
        })
}

struct Each<F>(F);

impl<F: for<'b> Fn(&'b Builder, &Here<'b>) -> Flow<'b>> Guest for Each<F> {
    fn source(&self, pc: u32) -> Source {
        Source::Ram(pc)
    }
    fn translate<'b>(&mut self, builder: &'b Builder, here: &Here<'b>) -> Step<'b> {
        Step {
            size: 4,
            cost: 1,
            flow: (self.0)(builder, here),
        }
    }
}

// Says what the closure is, which the compiler does not see by itself.
fn each<F>(translate: F) -> Each<F>
where
    F: for<'b> Fn(&'b Builder, &Here<'b>) -> Flow<'b>,
{
    Each(translate)
}

// Blocks of up to eight instructions.
fn run<F>(compiler: &mut Compiler, board: &mut Board, deadline: u64, translate: F) -> Left
where
    F: for<'b> Fn(&'b Builder, &Here<'b>) -> Flow<'b>,
{
    compiler.run(board, START, 0, deadline, |_, builder| {
        record(&mut each(&translate), builder, START.into(), 8);
    })
}

fn tell_device<'b>(builder: &'b Builder, retry: Option<Retry>) -> Flow<'b> {
    let access = Access {
        width: Width::Word,
        region: None,
        extra: None,
        clock: 0,
        note: 0,
        retry,
    };
    builder.store(Sym::Imm(DEVICE), Sym::Imm(1), access);
    Flow::Next
}

#[test]
fn a_store_that_changes_several_words_stops_the_block_it_changes() {
    let (ours, other) = (START + 4, 0x200);
    for words in [[ours, other], [other, ours]] {
        for mut compiler in compilers(false) {
            let mut board = Board::new(Device::Overwrite(words));
            compiler.run(&mut board, other, 0, 1, |_, builder| {
                builder.source(other, other + 4);
                builder.exit(Sym::Imm(0), 1, None);
            });
            let left = run(&mut compiler, &mut board, 100, |builder, here| {
                if here.pc == START {
                    return tell_device(builder, Some(here.retry(false)));
                }
                builder.set(1, Sym::Imm(0xbad));
                Flow::Next
            });
            assert_eq!((left.pc, left.next), (START, Next::Interpret));
            assert_eq!(board.regs[1], 0, "ran what was overwritten");
        }
    }
}

#[test]
fn with_exact_deadlines_nothing_is_interpreted_once_the_time_is_up() {
    for exact in [false, true] {
        for (device, deadline) in [(Device::Nothing, 1), (Device::Stop, 100)] {
            for mut compiler in compilers(exact) {
                let mut board = Board::new(device);
                let left = run(&mut compiler, &mut board, deadline, |builder, here| {
                    if here.pc != START {
                        return Flow::Interpret;
                    }
                    tell_device(builder, None)
                });
                assert_eq!((left.pc, left.now), (START + 4, 1));
                let next = if exact { Next::Run } else { Next::Interpret };
                assert_eq!(left.next, next);
                // With time left, it says what to do.
                let left = compiler.run(&mut board, left.at(), 1, 9, |_, _| {});
                assert_eq!((left.now, left.next), (1, Next::Interpret));
            }
        }
    }
}

#[test]
fn a_deadline_can_be_as_far_away_as_time_goes() {
    for mut compiler in compilers(true) {
        let mut board = Board::new(Device::Nothing);
        let left = compiler.run(&mut board, START, 0, u64::MAX, |_, builder| {
            builder.exit(Sym::Imm(START), 1 << 20 | 1, None);
        });
        assert!(left.now > 1 << 20);
        assert_eq!(left.next, Next::Run);
    }
}

#[test]
fn a_slot_that_fails_after_a_call_is_left_to_the_interpreter() {
    for mut compiler in compilers(false) {
        let mut board = Board::new(Device::Nothing);
        (board.regs[1], board.regs[3]) = (0x300, 5);
        // Jumps to r1 and links to it. The call reads r1 and changes r3.
        let left = run(&mut compiler, &mut board, 100, |builder, here| {
            if here.pc == START {
                let target = builder.get(1);
                builder.set(1, Sym::Imm(START + 8));
                return Flow::Jump { target, slot: true };
            }
            let failed = builder.call_with(0, Sym::Imm(0), here.clock, &[1], &[3]);
            here.interpret_if(!failed.is_zero());
            Flow::Next
        });
        assert_eq!(left.at(), At::from(START));
        assert_eq!((left.now, left.next), (0, Next::Interpret));
        assert_eq!((board.regs[1], board.regs[3]), (0x300, 5));
    }
}

#[test]
fn a_slot_can_call_what_cannot_fail() {
    for mut compiler in compilers(false) {
        let mut board = Board::new(Device::Nothing);
        board.regs[1] = 0x300;
        let left = run(&mut compiler, &mut board, 1, |builder, here| {
            if here.pc == START {
                let target = builder.get(1);
                builder.set(1, Sym::Imm(START + 8));
                return Flow::Jump { target, slot: true };
            }
            builder.call_with(0, Sym::Imm(0), here.clock, &[1], &[3]);
            Flow::Next
        });
        assert_eq!((left.pc, left.now), (0x300, 2));
        assert_eq!((board.regs[1], board.regs[3]), (START + 8, 77));
    }
}

#[test]
#[should_panic(expected = "before it could fail")]
fn an_instruction_cannot_fail_after_it_changed_the_context() {
    let builder = Builder::default();
    let mut guest = each(|builder, here| {
        builder.set_context(5);
        here.interpret_if(builder.call(0, Sym::Imm(0), 0).is_zero());
        Flow::Next
    });
    record(&mut guest, &builder, START.into(), 1);
}

#[test]
#[should_panic(expected = "after a call changed registers")]
fn an_instruction_cannot_fail_after_a_call_that_changes_registers() {
    let mut compiler = compilers(false).next();
    // Nothing to test on this host.
    let compiler = compiler.as_mut().expect("after a call changed registers");
    run(
        compiler,
        &mut Board::new(Device::Nothing),
        1,
        |builder, here| {
            let retry = here.retry(false);
            builder.call_with(0, Sym::Imm(0), 0, &[], &[3]);
            tell_device(builder, Some(retry))
        },
    );
}

// Generated code cannot unwind, so this ends the process.
#[test]
fn a_machine_cannot_shrink_its_memory_during_a_call() {
    const CHILD: &str = "RECOMPILER_SHRINKS";
    if std::env::var_os(CHILD).is_some() {
        let mut compiler = compilers(false).last().unwrap();
        run(
            &mut compiler,
            &mut Board::new(Device::Shrink),
            1,
            |builder, _| tell_device(builder, None),
        );
        return;
    }
    if compilers(false).next().is_none() {
        return;
    }
    let name = "a_machine_cannot_shrink_its_memory_during_a_call";
    let child = this_test()
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(!child.status.success(), "it went on");
    let said = String::from_utf8_lossy(&child.stderr);
    assert!(said.contains("replaced its memory"), "{said}");
}

/// Its device takes ten cycles that nothing foresees.
struct Late(Board);

impl Machine for Late {
    fn parts(&mut self) -> Parts<'_> {
        self.0.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        None
    }
    fn store(&mut self, clock: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        clock.charge(10);
        Some(())
    }
    fn call(&mut self, clock: &mut Clock<'_>, _: u32, charge: u32) -> u32 {
        if charge == u32::MAX {
            clock.stop();
        } else {
            clock.charge(charge as i32);
        }
        clock.remaining()
    }
}

#[test]
fn remaining_counts_from_the_call_and_stops_at_zero() {
    for mut compiler in compilers(false) {
        let mut late = Late(Board::new(Device::Nothing));
        let left = compiler.run(&mut late, START, 100, 110, |_, b| {
            b.set(0, b.call(0, Sym::Imm(0), 2));
            b.set(1, b.call(0, Sym::Imm(3), 2));
            b.set(2, b.call(0, Sym::Imm(0), 8));
            b.set(3, b.call(0, Sym::Imm((-2i32) as u32), 8));
            b.set(4, b.call(0, Sym::Imm(u32::MAX), 8));
            b.exit(Sym::Imm(START), 9, None);
        });
        assert_eq!(late.0.regs[..5], [8, 5, 0, 1, 0]);
        assert_eq!(left.now, 110);
    }
}

impl Subject for Late {
    type State = ();
    fn interpret(&mut self, at: At, now: u64) -> (At, u64) {
        (at, now + 11)
    }
    fn record(&mut self, at: At, builder: &Builder) {
        tell_device(builder, None);
        builder.exit(Sym::Imm(at.pc), 1, None);
    }
    fn state(&mut self) {}
}

#[test]
fn lockstep_notices_a_block_that_ends_late() {
    let Some(mut lockstep) = Lockstep::new(layout(true)) else {
        return;
    };
    let late = lockstep.run(|| Late(Board::new(Device::Nothing)), START, 500, 1);
    assert!(late.unwrap_err().to_string().contains("by cycle"));
}

#[test]
fn shrinking_leaves_only_what_fails() {
    let program: Vec<u32> = (1..=50).collect();
    // Needs two that are far apart.
    let fails = |program: &[u32]| program[6] == 7 && program[40] == 41;
    let least = shrink(program, &0, fails);
    let left: Vec<_> = least.iter().filter(|op| **op != 0).collect();
    assert_eq!((least.len(), left), (50, vec![&7, &41]));
    assert_eq!(shrink(Vec::new(), &0, |_| true), []);
}

#[test]
fn a_call_can_read_what_an_earlier_instruction_changed() {
    for mut compiler in compilers(false) {
        let mut board = Board::new(Device::Nothing);
        let left = run(&mut compiler, &mut board, 2, |builder, here| {
            if here.pc == START {
                builder.set(2, Sym::Imm(9));
                return Flow::Next;
            }
            // The access can still go back: r2 is as it was before this one.
            let retry = here.retry(false);
            builder.set(1, Sym::Imm(7));
            builder.call_with(0, Sym::Imm(0), here.clock, &[2], &[]);
            tell_device(builder, Some(retry));
            Flow::End
        });
        assert_eq!((left.pc, left.now), (START + 8, 2));
        assert_eq!(board.regs[1..3], [7, 9]);
    }
}

#[test]
fn what_a_declined_instruction_recorded_does_not_count() {
    for mut compiler in compilers(false) {
        let mut board = Board::new(Device::Nothing);
        let left = run(&mut compiler, &mut board, 1, |builder, here| {
            let retry = here.retry(false);
            builder.call_with(0, Sym::Imm(0), 0, &[], &[3]);
            tell_device(builder, Some(retry));
            Flow::Interpret
        });
        assert_eq!((left.pc, left.now, left.next), (START, 0, Next::Interpret));
        assert_eq!(board.regs[3], 0);
    }
}

// Runs this program again, through an emulator if the tests need one.
fn this_test() -> std::process::Command {
    let this = std::env::current_exe().unwrap();
    let runner = std::env::var("RECOMPILER_TEST_RUNNER").unwrap_or_default();
    let mut words = runner.split_whitespace();
    let Some(program) = words.next() else {
        return std::process::Command::new(this);
    };
    let mut command = std::process::Command::new(program);
    command.args(words).arg(this);
    command
}

fn with_regions(places: [(u32, u32); 2]) {
    let regions = places.map(|(mask, value)| Region {
        mask,
        value,
        size: 1 << 10,
        holds_code: false,
    });
    let _ = Compiler::new(Layout {
        regions: regions.to_vec(),
        ..layout(false)
    });
}

#[test]
fn regions_can_be_told_apart_by_any_bit_that_both_look_at() {
    with_regions([(0xff80_0000, 0), (0xffff_fc00, 0x1f80_0000)]);
}

#[test]
#[should_panic(expected = "two regions share addresses")]
fn regions_cannot_share_addresses() {
    with_regions([(0x8000_0000, 0), (0x4000_0000, 0)]);
}

#[test]
#[should_panic(expected = "a region that no address belongs to")]
fn a_region_has_to_have_addresses() {
    with_regions([(0x8000_0000, 1), (0x8000_0000, 0x8000_0000)]);
}

/// Instructions that do nothing and take this long. Goes to r1 after them.
struct Costs(&'static [u32]);

impl Guest for Costs {
    fn source(&self, pc: u32) -> Source {
        Source::Ram(pc)
    }
    fn translate<'b>(&mut self, builder: &'b Builder, here: &Here<'b>) -> Step<'b> {
        let index = (here.pc - START) as usize / 4;
        let target = builder.get(1);
        Step {
            size: 4,
            cost: self.0[index],
            flow: if index + 1 < self.0.len() {
                Flow::Next
            } else {
                Flow::Jump {
                    target,
                    slot: false,
                }
            },
        }
    }
}

fn run_costs(exact: bool, costs: &'static [u32], deadline: u64) -> Vec<Left> {
    let run = |mut compiler: Compiler| {
        let mut board = Board::new(Device::Nothing);
        board.regs[1] = 0x300;
        compiler.run(&mut board, START, 0, deadline, |_, builder| {
            record(&mut Costs(costs), builder, START.into(), 8);
        })
    };
    compilers(exact).map(run).collect()
}

#[test]
fn a_block_that_takes_no_time_does_not_run_on() {
    for left in run_costs(false, &[0, 0], 10) {
        // The core interprets what follows, so this cannot go round for ever.
        assert_eq!((left.pc, left.now, left.next), (0x300, 0, Next::Interpret));
    }
}

#[test]
fn an_exact_deadline_comes_before_an_instruction_that_takes_no_time() {
    for left in run_costs(true, &[1, 0], 1) {
        assert_eq!((left.pc, left.now, left.next), (START, 0, Next::Finish));
    }
    for left in run_costs(true, &[1, 0], 2) {
        assert_eq!((left.pc, left.now), (0x300, 1));
    }
}

#[test]
fn a_misaligned_address_is_refused_whether_or_not_it_is_known() {
    for is_known in [false, true] {
        for is_load in [false, true] {
            for mut compiler in compilers(false) {
                let mut board = Board::new(Device::Nothing);
                board.regs[1] = 0x201;
                board.ram[0x200] = 7;
                let left = run(&mut compiler, &mut board, 100, |builder, here| {
                    let address = if is_known {
                        Sym::Imm(0x201)
                    } else {
                        builder.get(1)
                    };
                    let access = Access {
                        width: Width::Half,
                        region: Some(0),
                        extra: None,
                        clock: here.clock,
                        note: 0,
                        retry: Some(here.retry(false)),
                    };
                    if is_load {
                        let value = builder.load(address, false, access);
                        builder.set(2, value.wrapping_add(builder.get(3)));
                    } else {
                        builder.store(address, Sym::Imm(9), access);
                    }
                    Flow::End
                });
                assert_eq!((left.pc, left.now, left.next), (START, 0, Next::Interpret));
                assert_eq!((board.regs[2], board.ram[0x200]), (0, 7));
            }
        }
    }
}

/// Has memory that is no region and does nothing else.
struct Simple {
    board: Board,
    memory: [u8; 16],
    /// How often it was asked the long way.
    asked: u32,
    /// The time at each access.
    times: Vec<u64>,
}

impl Simple {
    fn place(address: u32, width: u32) -> Option<std::ops::Range<usize>> {
        let at = address.wrapping_sub(DEVICE) as usize;
        (at < 16).then_some(at..at + width as usize)
    }
}

impl Machine for Simple {
    const SIMPLE: bool = true;

    fn parts(&mut self) -> Parts<'_> {
        self.board.parts()
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32> {
        self.asked += 1;
        self.simple_load(clock.now(), address, width, note)
    }
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()> {
        self.asked += 1;
        self.simple_store(clock.now(), address, width, value)
            .then_some(())
    }
    fn simple_load(&mut self, now: u64, address: u32, width: u32, _: u8) -> Option<u32> {
        if matches!(self.board.device, Device::Shrink) {
            self.board.ram.truncate(SIZE / 2);
        }
        self.times.push(now);
        // The bits above are not part of the value.
        let mut bytes = [0xff; 4];
        bytes[..width as usize].copy_from_slice(&self.memory[Self::place(address, width)?]);
        Some(u32::from_le_bytes(bytes))
    }
    fn simple_store(&mut self, now: u64, address: u32, width: u32, value: u32) -> bool {
        let Some(place) = Self::place(address, width) else {
            return false;
        };
        if matches!(self.board.device, Device::Shrink) {
            self.board.ram.truncate(SIZE / 2);
        }
        self.times.push(now);
        self.memory[place].copy_from_slice(&value.to_le_bytes()[..width as usize]);
        true
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        0
    }
}

#[test]
fn simple_accesses_cannot_shrink_memory_before_resuming_generated_code() {
    const CHILD: &str = "RECOMPILER_SIMPLE_SHRINK";
    let Some(mut compiler) = compilers(false).last() else {
        return;
    };
    if let Ok(case) = std::env::var(CHILD) {
        let mut machine = Simple {
            board: Board::new(Device::Shrink),
            memory: [0; 16],
            asked: 0,
            times: Vec::new(),
        };
        compiler.run(&mut machine, START, 0, 1, |_, b| {
            let access = Access {
                width: Width::Word,
                region: None,
                extra: None,
                clock: 0,
                note: 0,
                retry: case
                    .contains("retry")
                    .then(|| b.retry(false, START, 0, None)),
            };
            if case.starts_with("load") {
                b.set(1, b.load(Sym::Imm(DEVICE), false, access));
            } else {
                b.store(Sym::Imm(DEVICE), Sym::Imm(1), access);
            }
            b.exit(Sym::Imm(START + 4), 1, None);
        });
        return;
    }
    // With a retry the callback returns through the miss handler instead.
    let name = "simple_accesses_cannot_shrink_memory_before_resuming_generated_code";
    for case in ["load", "store", "load-retry", "store-retry"] {
        let child = this_test()
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, case)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stderr);
        assert!(!child.status.success(), "{case} went on");
        assert!(said.contains("replaced its memory"), "{case}: {said}");
    }
}

#[test]
fn memory_that_does_nothing_else_is_not_asked_the_long_way() {
    // At an offset, and what a signed and an unsigned load get from there.
    let cases = [
        (Width::Byte, 3, 0x8000_0085, [0xffff_ff85, 0x85]),
        (Width::Half, 6, 0x1234_9abc, [0xffff_9abc, 0x9abc]),
        (Width::Word, 8, 0x8765_4321, [0x8765_4321; 2]),
    ];
    for (width, at, value, loaded) in cases {
        for retries in [false, true] {
            for mut compiler in compilers(false) {
                let mut machine = Simple {
                    board: Board::new(Device::Nothing),
                    memory: [0; 16],
                    asked: 0,
                    times: Vec::new(),
                };
                for _ in 0..2 {
                    machine.memory = [0; 16];
                    machine.board.regs = vec![0, DEVICE + at, value, 0, 0, 5, 6, 0];
                    let left = compiler.run(&mut machine, START, 1000, 1001, |_, builder| {
                        let mut guest = each(|builder: &Builder, here: &Here<'_>| {
                            let access = Access {
                                width,
                                region: None,
                                extra: None,
                                clock: here.clock,
                                note: 0,
                                retry: retries.then(|| here.retry(false)),
                            };
                            match here.pc - START {
                                0 => builder.store(builder.get(1), builder.get(2), access),
                                4 => builder.set(3, builder.load(builder.get(1), true, access)),
                                8 => builder.set(4, builder.load(builder.get(1), false, access)),
                                _ => {
                                    // Both sides of the calls.
                                    let sum = builder.get(5).wrapping_add(builder.get(6));
                                    builder.set(5, sum);
                                    return Flow::End;
                                }
                            }
                            Flow::Next
                        });
                        record(&mut guest, builder, START.into(), 8);
                    });
                    assert_eq!(left.pc, START + 16);
                    assert_eq!(machine.board.regs[3..6], [loaded[0], loaded[1], 11]);
                    assert_eq!(machine.asked, 0, "{width:?} {retries}");
                    assert_eq!(std::mem::take(&mut machine.times), [1000, 1001, 1002]);
                }
            }
        }
    }
}

#[test]
fn even_simple_memory_leaves_it_to_the_interpreter_where_that_is_asked_for() {
    // At a misaligned address, or for a load that always has to be.
    for (at, loads) in [(1, false), (0, true)] {
        for mut compiler in compilers(false) {
            let mut machine = Simple {
                board: Board::new(Device::Nothing),
                memory: [7; 16],
                asked: 0,
                times: Vec::new(),
            };
            machine.board.regs[1] = DEVICE + at;
            let left = compiler.run(&mut machine, START, 0, 1, |_, builder| {
                let mut guest = each(|builder: &Builder, here: &Here<'_>| {
                    let access = Access {
                        width: Width::Half,
                        region: Some(0),
                        extra: None,
                        clock: 0,
                        note: 0,
                        retry: Some(here.retry(loads)),
                    };
                    builder.set(2, builder.load(builder.get(1), false, access));
                    Flow::End
                });
                record(&mut guest, builder, START.into(), 8);
            });
            assert_eq!((left.pc, left.next), (START, Next::Interpret));
            assert_eq!((machine.board.regs[2], machine.asked), (0, 0));
        }
    }
}

/// Steps between two instructions that set r1, and records them wrongly.
struct Wrong {
    board: Board,
    how: How,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Right,
    Register,
    Address,
    Time,
    Interrupt,
}

impl Machine for Wrong {
    fn parts(&mut self) -> Parts<'_> {
        self.board.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        None
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        None
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        0
    }
}

impl Subject for Wrong {
    type State = u32;
    fn events(&mut self, mut at: At, _: u64, deadline: u64) -> (At, u64) {
        // A pending interrupt is visible only when choosing the next PC.
        if self.board.regs[2] != 0 {
            at.pc = 0x400;
        }
        (at, deadline)
    }
    fn interpret(&mut self, at: At, now: u64) -> (At, u64) {
        self.board.regs[1] = 5;
        (At::from(at.pc ^ 4), now + 1)
    }
    fn record(&mut self, at: At, builder: &Builder) {
        let is = |how| self.how == how;
        builder.set(1, Sym::Imm(if is(How::Register) { 6 } else { 5 }));
        if is(How::Interrupt) {
            builder.set(2, Sym::Imm(1));
        }
        let next = at.pc ^ if is(How::Address) { 8 } else { 4 };
        builder.exit(Sym::Imm(next), if is(How::Time) { 2 } else { 1 }, None);
    }
    fn state(&mut self) -> u32 {
        self.board.regs[1]
    }
}

#[test]
fn lockstep_notices_whatever_is_wrong() {
    let Some(mut lockstep) = Lockstep::new(layout(false)) else {
        return;
    };
    for how in [
        How::Right,
        How::Register,
        How::Address,
        How::Time,
        How::Interrupt,
    ] {
        let make = || Wrong {
            board: Board::new(Device::Nothing),
            how,
        };
        let result = lockstep.run(make, START, 50, 1);
        assert_eq!(result.is_ok(), how == How::Right, "{how:?}");
        // The recording is wrong already, not only the code for it.
        assert!(result.err().is_none_or(|mismatch| !mismatch.only_generated));
    }
}

/// Goes round without taking time, which no program may.
struct Stuck(Board);

impl Machine for Stuck {
    fn parts(&mut self) -> Parts<'_> {
        self.0.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        None
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        None
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        0
    }
}

impl Subject for Stuck {
    type State = ();
    fn interpret(&mut self, at: At, now: u64) -> (At, u64) {
        (at, now)
    }
    fn record(&mut self, _: At, _: &Builder) {}
    fn state(&mut self) {}
}

#[test]
#[should_panic(expected = "takes no time")]
fn lockstep_does_not_wait_for_a_program_that_takes_no_time() {
    let mut lockstep = Lockstep::new(layout(true)).expect("takes no time");
    let _ = lockstep.run(|| Stuck(Board::new(Device::Nothing)), START, 50, 1);
}
