//! Runs a recorded block without generating code for it.
//!
//! Most blocks run a few times at most, which is over sooner than generating
//! them would be. This must do just what generated code does, to the cycle:
//! then nobody can tell when a block changed from one to the other.

use crate::compiler::REFUSED;
use crate::compiler::{Clock, Runtime};
use crate::ir::{Arg, Block, Op, Retry};
use crate::{Access, Layout, Machine};

struct Direct<'a, M> {
    machine: &'a mut M,
    runtime: &'a mut Runtime,
    layout: &'a Layout,
    block: &'a Block,
    // The result of each operation so far.
    values: &'a mut [u32],
    // Whether each ever missed its region.
    missed: &'a mut [bool],
}

/// `None` if the core has to repeat the instruction.
type Done<T> = Option<T>;

pub(crate) fn run<M: Machine>(
    block: &Block,
    layout: &Layout,
    machine: &mut M,
    runtime: &mut Runtime,
    values: &mut Vec<u32>,
    missed: &mut [bool],
) {
    values.resize(block.ops.len().max(values.len()), 0);
    let mut direct = Direct {
        machine,
        runtime,
        layout,
        block,
        values,
        missed,
    };
    for (i, op) in block.ops.iter().enumerate() {
        match direct.op(i, op) {
            Ok(value) => direct.values[i] = value,
            Err(leave) => return direct.leave(leave),
        }
    }
}

impl<M: Machine> Direct<'_, M> {
    #[inline(always)]
    fn value(&self, arg: Arg) -> u32 {
        match arg {
            Arg::Imm(n) => n,
            Arg::Val(id) => self.values[id as usize],
        }
    }

    // The result, or 0 without one, or else where to leave the block.
    #[inline(always)]
    fn op(&mut self, i: usize, op: &Op) -> Result<u32, u32> {
        Ok(match *op {
            Op::Get(slot) => self.machine.parts().registers[usize::from(slot)],
            Op::Put(slot, value) => {
                self.machine.parts().registers[usize::from(slot)] = self.value(value);
                0
            }
            Op::Bin(bin, a, b) => bin.apply(self.value(a), self.value(b)),
            Op::Test(cond, a, b) => cond.test(self.value(a), self.value(b)).into(),
            Op::Select(cond, a, b, yes, no) => {
                let chosen = if cond.test(self.value(a), self.value(b)) {
                    yes
                } else {
                    no
                };
                self.value(chosen)
            }
            Op::Float(op, mode, args) => {
                let mut known = [0; 3];
                for (known, &arg) in known.iter_mut().zip(&args[..op.operands()]) {
                    *known = self.value(arg);
                }
                mode.apply(op, known)
            }
            Op::Dot(mode, terms) => {
                let mut known = [[0; 2]; 4];
                let terms = &self.block.dots[terms as usize];
                for (known, term) in known.iter_mut().zip(terms) {
                    *known = term.map(|arg| self.value(arg));
                }
                mode.dot(&known[..terms.len()])
            }
            Op::Transform(mode, slots) => {
                let [matrix, vector, to] = slots.map(usize::from);
                let registers = &mut *self.machine.parts().registers;
                let row = |i| [0, 1, 2, 3].map(|j| [vector + j, matrix + 4 * j + i]);
                let result = [0, 1, 2, 3]
                    .map(|i| mode.dot(&row(i).map(|term| term.map(|slot| registers[slot]))));
                registers[to..to + 4].copy_from_slice(&result);
                0
            }
            Op::Load(access, address, signed) => {
                let value = self.load(i, &access, address);
                let value = value.ok_or_else(|| repeat(&access))?;
                access.width.extend(value, signed)
            }
            Op::Store(access, address, value) => {
                let done = self.store(i, &access, address, self.value(value));
                done.map(|()| 0).ok_or_else(|| repeat(&access))?
            }
            Op::Call { id, arg, clock } => {
                let arg = self.value(arg);
                self.ask(clock, |machine, clock| machine.call(clock, id, arg))
            }
            Op::Prefetch { id, arg, clock } => {
                let arg = self.value(arg);
                if !self.layout.regions[0].can_prefetch(arg) {
                    self.ask(clock, |machine, clock| machine.call(clock, id, arg));
                }
                0
            }
            Op::Fetch(fetch) => {
                let line = self.layout.slots + usize::from(fetch.line);
                let holds = &mut self.machine.parts().registers[line];
                if holds.wrapping_sub(fetch.tag) > fetch.word.into() {
                    *holds = fetch.tag + u32::from(fetch.word);
                    self.charge(fetch.cycles.into());
                }
                0
            }
            Op::ExitIf(cond, a, b, leave) => {
                if cond.test(self.value(a), self.value(b)) {
                    return Err(leave);
                }
                0
            }
            Op::Exit(leave) => return Err(leave),
        })
    }

    fn leave(&mut self, leave: u32) {
        let leave = &self.block.leaves[leave as usize];
        for &(slot, value) in self.block.writes(leave) {
            let value = self.value(value);
            self.machine.parts().registers[usize::from(slot)] = value;
        }
        self.charge(leave.cost as i32);
        self.runtime.pc = self.value(leave.target);
        (self.runtime.context, self.runtime.next) = (leave.context, leave.next);
    }

    fn charge(&mut self, cycles: i32) {
        self.runtime.budget = self.runtime.budget.wrapping_sub(cycles);
    }

    fn ask<T>(&mut self, offset: u32, ask: impl FnOnce(&mut M, &mut Clock<'_>) -> T) -> T {
        let mut clock = Clock::new(self.runtime, offset);
        let answer = ask(self.machine, &mut clock);
        clock.stop_if_stale(self.machine.parts().code_map);
        answer
    }

    // The region that the block may use for an access, and the offset in it.
    #[inline(always)]
    fn find(&self, access: &Access, arg: Arg, address: u32) -> Option<(usize, usize)> {
        let expected = usize::from(access.region?);
        let computed = matches!(arg, Arg::Val(_));
        if computed && address & unwanted(access) != 0 {
            return None;
        }
        let regions = &self.layout.regions;
        let mut index = expected;
        if !regions.get(index)?.contains(address) {
            index ^= 1;
            let other = access.extra.is_some() && computed;
            if !other || !regions.get(index)?.contains(address) {
                return None;
            }
        }
        let offset = address & (regions[index].size - 1) & !(access.width.bytes() - 1);
        Some((index, offset as usize))
    }

    fn charge_extra(&mut self, access: &Access, region: usize) {
        if let Some(extra) = access.extra {
            self.charge(extra[region].into());
        }
    }

    // Whether the core has to repeat an access that hit no region.
    fn is_refused(&self, access: &Access, arg: Arg, address: u32, load: bool) -> bool {
        let Some(retry) = access.retry.filter(|_| self.is_expected(access, arg)) else {
            return false;
        };
        let computed = matches!(arg, Arg::Val(_));
        load && retry.rounds || computed && address & unwanted(access) != 0
    }

    // Whether the block does anything but call the machine.
    fn is_expected(&self, access: &Access, arg: Arg) -> bool {
        let region = access
            .region
            .and_then(|index| self.layout.regions.get(usize::from(index)));
        match arg {
            Arg::Imm(n) => region.is_some_and(|region| region.contains(n)),
            Arg::Val(_) => region.is_some(),
        }
    }

    fn load(&mut self, i: usize, access: &Access, arg: Arg) -> Done<u32> {
        let address = self.value(arg);
        let width = access.width.bytes();
        if let Some((region, at)) = self.find(access, arg, address) {
            let mut bytes = [0; 4];
            let size = width as usize;
            bytes[..size].copy_from_slice(&self.machine.parts().regions[region][at..at + size]);
            self.charge_extra(access, region);
            return Some(u32::from_le_bytes(bytes));
        }
        self.missed[i] = true;
        if self.is_refused(access, arg, address, true) {
            return None;
        }
        if M::SIMPLE {
            let now = self.runtime.now_at(access.clock);
            let value = (self.machine).simple_load(now, address, width, access.note);
            if value.is_some() {
                return value;
            }
        }
        let value = self.ask(access.clock, |machine, clock| {
            machine.load(clock, address, width, access.note)
        });
        assert!(value.is_some() || access.retry.is_some(), "{REFUSED}");
        value
    }

    fn store(&mut self, i: usize, access: &Access, arg: Arg, value: u32) -> Done<()> {
        let address = self.value(arg);
        let width = access.width.bytes();
        if let Some((region, at)) = self.find(access, arg, address) {
            let holds_code = self.layout.regions[region].holds_code;
            if !holds_code || !self.machine.parts().code_map.has_code(at as u32) {
                let size = width as usize;
                self.machine.parts().regions[region][at..at + size]
                    .copy_from_slice(&value.to_le_bytes()[..size]);
                self.charge_extra(access, region);
                return Some(());
            }
        }
        self.missed[i] = true;
        if self.is_refused(access, arg, address, false) {
            return None;
        }
        if M::SIMPLE {
            let now = self.runtime.now_at(access.clock);
            if self.machine.simple_store(now, address, width, value) {
                return Some(());
            }
        }
        let block = &self.block;
        let is_ours =
            |offset: u32| (block.itself()).any(|(start, end)| (start..end).contains(&offset));
        let region = self.layout.regions.first();
        let offset = region.and_then(|region| region.code_at(address));
        if access.retry.is_some() && offset.is_some_and(is_ours) {
            return None;
        }
        if access.retry.is_none() {
            let done = self.ask(access.clock, |machine, clock| {
                machine.store(clock, address, width, value)
            });
            assert!(done.is_some(), "{REFUSED}");
            return Some(());
        }
        let changed = self.ask(access.clock, |machine, clock| {
            machine.parts().code_map.listen();
            let done = machine.store(clock, address, width, value);
            let written = machine.parts().code_map.heard();
            done.map(|()| written.iter().any(|&offset| is_ours(offset)))
        });
        (!changed?).then_some(())
    }
}

fn repeat(access: &Access) -> u32 {
    let leave = access.retry.map(|retry| retry.leave);
    leave.expect("only an access that can be repeated is refused")
}

/// Bits that the address must not have for the block to do the access.
pub(crate) fn unwanted(access: &Access) -> u32 {
    match access.retry {
        Some(Retry { rounds: false, .. }) => access.width.bytes() - 1,
        _ => 0,
    }
}
