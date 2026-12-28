//! ARM64.

mod encode;

use crate::compiler::{COPIES, MOST_BURSTS, Runtime, TARGETS, Target, scatter};
use crate::emit::{Assembler, Function, Label, NEAR, Operand, Origin, Place, R};
use crate::ir::{Bin, Cond};
use crate::{Burst, CodeMap, FloatMode, FloatOp, Layout, Region, Width};
use encode::{Cc, Encoder, FAR, Fp, S, SP, W, ZERO};
use std::mem::{offset_of, size_of};

/// Takes a block's address too.
pub(crate) type Enter = unsafe extern "C" fn(*mut Runtime, usize);

// Registers with one job throughout. Calls preserve them all.
const REGISTERS: u32 = 19;
const REGIONS: [u32; 2] = [20, 24];
const BUDGET: W = W(21);
const RUNTIME: u32 = 22;
const PAGES: u32 = 23;

const T0: W = W(0);
const T1: W = W(1);
const T2: W = W(2);
const T3: W = W(3);
// `Runtime::first_mask`. Calls destroy it.
const FIRST_MASK: W = W(17);
const F0: S = S(0);
const F1: S = S(1);
const F2: S = S(2);

const FRAME: u32 = 512;

pub(crate) struct Asm {
    e: Encoder,
    // Where the block goes, in instructions.
    origin: Origin,
    // Whether anything may use `FIRST_MASK`.
    masks: bool,
}

fn w(r: R) -> W {
    debug_assert!(!r.is_float());
    W(u32::from(r.0))
}

fn s(r: R) -> S {
    debug_assert!(r.is_float());
    S(u32::from(r.0) - 32)
}

fn condition(cond: Cond) -> Cc {
    match cond {
        Cond::Eq => Cc::Eq,
        Cond::Ne => Cc::Ne,
        Cond::LtSigned => Cc::Lt,
        Cond::GeSigned => Cc::Ge,
        Cond::LtUnsigned => Cc::Lo,
        Cond::GeUnsigned => Cc::Hs,
    }
}

// The last offset that a store of two registers can name.
const FURTHEST_PAIR: u32 = 63 * 4;

impl Asm {
    fn reg(&mut self, operand: Operand, scratch: W) -> W {
        match operand {
            Operand::Reg(r) if r.is_float() => {
                self.e.bits(scratch, s(r));
                scratch
            }
            Operand::Reg(r) => w(r),
            Operand::Imm(0) => ZERO,
            Operand::Imm(n) => {
                self.e.imm(scratch, n);
                scratch
            }
        }
    }

    fn number(&mut self, operand: Operand, scratch: S) -> S {
        match operand {
            Operand::Reg(r) => s(r),
            Operand::Imm(n) => {
                let bits = self.reg(Operand::Imm(n), T0);
                self.e.number(scratch, bits);
                scratch
            }
        }
    }

    // `scratch` can hold the second operand.
    fn compare(&mut self, a: Operand, b: Operand, scratch: W) {
        let a = self.reg(a, T0);
        if let Operand::Imm(n) = b
            && a != ZERO
            && self.e.cmp_imm(a, n)
        {
            return;
        }
        let b = self.reg(b, scratch);
        self.e.cmp(a, b);
    }

    fn bin_imm(&mut self, bin: Bin, d: W, n: W, imm: u32) -> bool {
        match bin {
            Bin::Add => return self.e.add_imm(d, n, imm),
            Bin::Sub => return self.e.add_imm(d, n, imm.wrapping_neg()),
            Bin::And => return self.e.and_imm(d, n, imm),
            Bin::Or => return self.e.orr_imm(d, n, imm),
            Bin::Xor if imm == u32::MAX => self.e.mvn(d, n),
            Bin::Xor => return self.e.eor_imm(d, n, imm),
            Bin::Shl => self.e.lsl_imm(d, n, imm & 31),
            Bin::Shr => self.e.lsr_imm(d, n, imm & 31),
            Bin::Sar => self.e.asr_imm(d, n, imm & 31),
            _ => return false,
        }
        true
    }

    fn settled(&mut self, place: Place, scratch: W) -> W {
        match place {
            Place::Known(n) => self.reg(Operand::Imm(n), scratch),
            Place::Held(r) => self.reg(Operand::Reg(r), scratch),
            Place::Spilled(word) => {
                self.e.ldr(scratch, SP, word * 4);
                scratch
            }
        }
    }
}

// Of 32 bytes in a region.
fn burst_offset(e: &mut Encoder, to: W, address: W, size: u32) {
    match (size - 1) & !31 {
        0 => e.imm(to, 0),
        offset => {
            let done = e.and_imm(to, address, offset);
            debug_assert!(done, "a run of ones");
        }
    }
}

impl Assembler for Asm {
    const SCRATCH: [R; 4] = [R(0), R(1), R(2), R(3)];
    #[rustfmt::skip]
    const VOLATILE: &'static [R] = &[
        R(4), R(5), R(6), R(7), R(8), R(9), R(10), R(11), R(12), R(13), R(14), R(15),
    ];
    const PRESERVED: &'static [R] = &[R(25), R(26), R(27), R(28)];
    #[rustfmt::skip]
    const FLOATS: &'static [R] = &[
        R(48), R(49), R(50), R(51), R(52), R(53), R(54), R(55), R(56), R(57), R(58), R(59),
        R(60), R(61), R(62), R(63),
    ];
    const TRANSFORMS: bool = true;
    const NEAR: bool = true;
    const STACK: u32 = FRAME / 4;
    const DIVIDES: bool = true;
    const REACHES_ALL: bool = false;

    fn fuses() -> bool {
        true
    }

    fn new(origin: u32, buffer: Vec<u8>) -> Self {
        Self {
            e: Encoder::new(buffer),
            origin: Origin::new(origin / 4),
            masks: true,
        }
    }

    fn prepare(&mut self, layout: &Layout) {
        // See `enter_region`.
        self.masks = layout
            .regions
            .first()
            .is_some_and(|region| region.value != 0);
    }

    fn here(&self) -> u32 {
        self.origin.at(self.e.len()) * 4
    }

    fn go_to(&mut self, place: u32) {
        self.origin.go_to(place / 4, self.e.len());
    }

    fn finish(self) -> Vec<u8> {
        self.e.finish()
    }

    fn trampoline(&mut self) -> (u32, u32) {
        let saved = [(29, 30), (19, 20), (21, 22), (23, 24), (25, 26), (27, 28)];
        let budget = offset_of!(Runtime, budget) as u32;
        let regions = offset_of!(Runtime, regions) as u32;
        let e = &mut self.e;
        e.sub_x(SP, SP, 96);
        for (i, &(x, y)) in saved.iter().enumerate() {
            e.stp_x(x, y, SP, 16 * i as u32);
        }
        e.sub_x(SP, SP, FRAME);
        e.mov_x(RUNTIME, 0);
        e.ldr_x(REGISTERS, 0, offset_of!(Runtime, registers) as u32);
        e.ldr_x(REGIONS[0], 0, regions);
        e.ldr_x(REGIONS[1], 0, regions + 8);
        e.ldr_x(PAGES, 0, offset_of!(Runtime, pages) as u32);
        e.ldr(BUDGET, 0, budget);
        e.ldr(FIRST_MASK, 0, offset_of!(Runtime, first_mask) as u32);
        e.add_x(2, SP, 0);
        e.str_x(2, 0, offset_of!(Runtime, stack) as u32);
        e.br(1);
        let leave = self.here();
        let e = &mut self.e;
        e.str(T0, RUNTIME, offset_of!(Runtime, pc) as u32);
        e.str(T1, RUNTIME, offset_of!(Runtime, site) as u32);
        e.str(T2, RUNTIME, offset_of!(Runtime, context) as u32);
        let left = self.here();
        let e = &mut self.e;
        e.str(BUDGET, RUNTIME, budget);
        e.add_x(SP, SP, FRAME);
        for (i, &(x, y)) in saved.iter().enumerate() {
            e.ldp_x(x, y, SP, 16 * i as u32);
        }
        e.add_x(SP, SP, 96);
        e.ret();
        (leave, left)
    }

    fn link(site: u32, to: u32, was: [u8; 4]) -> (u32, [u8; 4]) {
        let branch = Encoder::redirect(u32::from_le_bytes(was), site / 4, to / 4);
        (site, branch.to_le_bytes())
    }

    fn reaches(site: u32, to: u32) -> bool {
        (to.wrapping_sub(site) as i32).unsigned_abs() < crate::emit::LONGEST
    }

    fn site(&self, label: Label) -> u32 {
        self.origin.at(label.0) * 4
    }

    fn set(&mut self, d: R, n: u32) {
        self.e.imm(w(d), n);
    }

    fn copy(&mut self, d: R, from: R) {
        match (d.is_float(), from.is_float()) {
            (false, false) => self.e.mov(w(d), w(from)),
            (false, true) => self.e.bits(w(d), s(from)),
            (true, false) => self.e.number(s(d), w(from)),
            (true, true) => self.e.fp(Fp::Move, s(d), s(from)),
        }
    }

    fn read_stack(&mut self, d: R, word: u32) {
        self.read(d, SP, word * 4);
    }

    fn write_stack(&mut self, word: u32, from: R) {
        self.write(from, SP, word * 4);
    }

    fn read_slot(&mut self, d: R, slot: u16) {
        self.read(d, REGISTERS, u32::from(slot) * 4);
    }

    fn write_slot(&mut self, slot: u16, value: Operand) {
        if let Operand::Reg(r) = value {
            return self.write(r, REGISTERS, u32::from(slot) * 4);
        }
        let value = self.reg(value, T1);
        self.e.str(value, REGISTERS, u32::from(slot) * 4);
    }

    // Neighbours go in pairs.
    fn write_slots(&mut self, writes: &[(u8, Place)]) {
        let mut rest = writes;
        while let [(slot, value), tail @ ..] = rest {
            let offset = u32::from(*slot) * 4;
            if let Place::Held(r) = value
                && r.is_float()
            {
                if let [(next, Place::Held(second)), after @ ..] = tail
                    && *next == slot + 1
                    && offset <= FURTHEST_PAIR
                    && second.is_float()
                {
                    self.e.stp_s(s(*r), s(*second), REGISTERS, offset);
                    rest = after;
                } else {
                    self.write_slot((*slot).into(), Operand::Reg(*r));
                    rest = tail;
                }
                continue;
            }
            let first = self.settled(*value, T1);
            if let [(next, second), after @ ..] = tail
                && *next == slot + 1
                && offset <= FURTHEST_PAIR
                && !matches!(second, Place::Held(r) if r.is_float())
            {
                let second = self.settled(*second, T2);
                self.e.stp(first, second, REGISTERS, offset);
                rest = after;
            } else {
                self.e.str(first, REGISTERS, offset);
                rest = tail;
            }
        }
    }

    fn bin(&mut self, bin: Bin, d: R, a: Operand, b: Operand) {
        let (d, n) = (w(d), self.reg(a, T0));
        if let Operand::Imm(imm) = b
            && n != ZERO
            && self.bin_imm(bin, d, n, imm)
        {
            return;
        }
        let m = self.reg(b, T1);
        let e = &mut self.e;
        match bin {
            Bin::Add => e.add(d, n, m),
            Bin::Sub => e.sub(d, n, m),
            Bin::And => e.and(d, n, m),
            Bin::Or => e.orr(d, n, m),
            Bin::Xor => e.eor(d, n, m),
            Bin::Shl => e.lsl(d, n, m),
            Bin::Shr => e.lsr(d, n, m),
            Bin::Sar => e.asr(d, n, m),
            Bin::Mul => e.mul(d, n, m),
            Bin::MulHighSigned => e.mul_high(d, n, m, true),
            Bin::MulHighUnsigned => e.mul_high(d, n, m, false),
            Bin::DivSigned => e.sdiv(d, n, m),
            Bin::DivUnsigned => e.udiv(d, n, m),
        }
    }

    fn test(&mut self, cond: Cond, d: R, a: Operand, b: Operand) {
        self.compare(a, b, T1);
        self.e.cset(w(d), condition(cond));
    }

    fn select(&mut self, cond: Cond, d: R, [a, b]: [Operand; 2], [yes, no]: [Operand; 2]) {
        let yes = self.reg(yes, T2);
        let no = self.reg(no, T3);
        self.compare(a, b, T1);
        self.e.csel(w(d), yes, no, condition(cond));
    }

    fn branch_if(&mut self, cond: Cond, a: Operand, b: Operand) -> Label {
        if let (Cond::Eq | Cond::Ne, Operand::Imm(0)) = (cond, b) {
            let a = self.reg(a, T0);
            return if cond == Cond::Eq {
                self.e.cbz(a)
            } else {
                self.e.cbnz(a)
            };
        }
        self.compare(a, b, T1);
        self.e.b_cond(condition(cond))
    }

    fn extend(&mut self, d: R, from: R, width: Width, signed: bool) {
        let bits = width.bytes() * 8;
        match (width, signed) {
            (Width::Word, _) => self.copy(d, from),
            (_, true) => self.e.sign_extend(w(d), w(from), bits),
            (_, false) => self.e.field(w(d), w(from), 0, bits),
        }
    }

    fn float(&mut self, op: FloatOp, _: FloatMode, d: R, args: &[Operand]) {
        if op == FloatOp::FromInt {
            let from = self.reg(args[0], T0);
            return self.e.convert_int(s(d), from);
        }
        let a = self.number(args[0], F0);
        // At least one is not a constant.
        let free = if a == F0 { F1 } else { F0 };
        let b = args.get(1).map_or(a, |&b| self.number(b, free));
        let free = if b == F0 || a == F0 { F1 } else { F0 };
        let e = &mut self.e;
        match op {
            FloatOp::Add => e.fp2(Fp::Add, s(d), a, b),
            FloatOp::Sub => e.fp2(Fp::Sub, s(d), a, b),
            FloatOp::Mul => e.fp2(Fp::Mul, s(d), a, b),
            FloatOp::Div => e.fp2(Fp::Div, s(d), a, b),
            FloatOp::MulAdd => {
                let c = self.number(args[2], free);
                self.e.mul_add(s(d), a, b, c);
            }
            FloatOp::Sqrt => e.fp(Fp::Sqrt, s(d), a),
            FloatOp::Neg => e.fp(Fp::Neg, s(d), a),
            FloatOp::Abs => e.fp(Fp::Abs, s(d), a),
            FloatOp::ToInt => e.chop_to_int(w(d), a),
            FloatOp::Equal | FloatOp::Less => {
                e.fcmp(a, b);
                e.cset(w(d), if op == FloatOp::Equal { Cc::Eq } else { Cc::Mi });
            }
            FloatOp::FromInt => {}
        }
    }

    fn dot(&mut self, d: R, terms: &[[Operand; 2]]) {
        for (i, &[a, b]) in terms.iter().enumerate() {
            let first = if i == 0 { F0 } else { F1 };
            self.widen(first, a);
            let second = if a == b {
                first
            } else {
                self.widen(F2, b);
                F2
            };
            // Products are exact, so this rounds nothing but the sum.
            if i == 0 {
                self.e.fp2(Fp::MulWide, F0, F0, second);
            } else {
                self.e.mul_add_wide(F0, F1, second, F0);
            }
        }
        self.e.fp(Fp::Narrow, s(d), F0);
    }

    // With one half of the result in each vector of two. The products are
    // exact, so this rounds as `dot` does.
    fn transform(&mut self, [matrix, vector, to]: [u8; 3]) {
        let ([x, y], [low, high]) = ([S(0), S(1)], [S(2), S(3)]);
        let offset = |slot: u8| u32::from(slot) * 4;
        let e = &mut self.e;
        e.ldr_vector(x, REGISTERS, offset(vector));
        // Load each column while the one before is in use.
        let columns = [[S(4), S(5)], [S(6), S(7)]];
        e.ldr_vector(columns[0][0], REGISTERS, offset(matrix));
        e.widen_high(y, x);
        e.widen_low(x, x);
        for column in 0..4 {
            let [a, b] = columns[column as usize % 2];
            e.widen_high(b, a);
            e.widen_low(a, a);
            if column < 3 {
                let next = columns[(column as usize + 1) % 2][0];
                e.ldr_vector(next, REGISTERS, offset(matrix + 4 * (column + 1)));
            }
            let by = if column < 2 { x } else { y };
            for (sum, half) in [(low, a), (high, b)] {
                e.mul_pair(sum, half, by, column % 2, column > 0);
            }
        }
        e.narrow_low(low, low);
        e.narrow_high(low, high);
        e.str_vector(low, REGISTERS, offset(to));
    }

    fn expect_mode(&mut self, number: u32) -> Label {
        self.e.ldr(T0, RUNTIME, offset_of!(Runtime, mode) as u32);
        self.e.cmp_imm(T0, number);
        self.e.b_cond(Cc::Ne)
    }

    fn enter_mode(&mut self, number: u32) {
        self.e.imm(T0, number);
        self.e.str(T0, RUNTIME, offset_of!(Runtime, mode) as u32);
        let control = offset_of!(Runtime, controls) as u32 + number * 4;
        self.e.ldr(T0, RUNTIME, control);
        self.e.set_control(T0);
    }

    fn enter_region(
        &mut self,
        (index, region): (usize, &Region),
        address: R,
        width: Width,
        low: u32,
    ) -> Label {
        let (address, e) = (w(address), &mut self.e);
        let mask = (region.size - 1) & !(width.bytes() - 1);
        let bits = region.mask | low;
        if region.value == 0 {
            // Without its top bit, both ends of an address can be next to each
            // other, which one constant can test.
            let shifted = bits << 1 | 1;
            if e.tst_imm(address, bits) {
            } else if bits >> 31 == 0 && encode::bitmask(shifted).is_some() {
                e.lsl_imm(T1, address, 1);
                e.tst_imm(T1, shifted);
            } else {
                e.imm(T1, bits);
                e.tst(address, T1);
            }
        } else if index == 0
            && encode::bitmask(bits).is_none()
            && e.eor_imm(T1, address, region.value)
        {
            // What differs has to be outside the mask, which needs no constant.
            if low & 3 != 3 {
                let done = e.and_imm(T1, T1, !3 | low);
                debug_assert!(done, "a run of ones");
            }
            e.tst(T1, FIRST_MASK);
        } else {
            if !e.and_imm(T1, address, bits) {
                e.imm(T1, bits);
                e.and(T1, address, T1);
            }
            if !e.cmp_imm(T1, region.value) {
                e.imm(T2, region.value);
                e.cmp(T1, T2);
            }
        }
        let miss = e.b_cond(Cc::Ne);
        if !e.and_imm(T1, address, mask) {
            e.imm(T1, mask);
            e.and(T1, address, T1);
        }
        miss
    }

    fn avoid_code(&mut self) -> Label {
        self.e.lsr_imm(T2, T1, CodeMap::PAGE_SHIFT);
        self.e.ldrb_at(T2, PAGES, T2);
        self.e.cbnz(T2)
    }

    fn prefetch(&mut self, region: usize) {
        self.e.prefetch_at(REGIONS[region], T1);
    }

    fn keep(&mut self, burst: &Burst, address: R, size: u32) -> Option<[Label; 4]> {
        let (address, e) = (w(address), &mut self.e);
        let waiting = offset_of!(Runtime, waiting) as u32;
        e.ldr(T0, RUNTIME, waiting);
        let done = e.cmp_imm(T0, COPIES);
        debug_assert!(done, "a small number");
        let copies = e.b_cond(Cc::Eq);
        e.imm(T1, burst.mask);
        e.and(T1, address, T1);
        e.imm(T2, burst.value);
        e.cmp(T1, T2);
        let other = e.b_cond(Cc::Ne);
        let done = e.cmp_imm(T0, MOST_BURSTS);
        debug_assert!(done, "a small number");
        let full = e.b_cond(Cc::Hs);
        burst_offset(e, T1, address, size);
        e.load_at(T2, REGIONS[1], T1, 4, false);
        if !e.tst_imm(T2, burst.needs) {
            e.imm(T3, burst.needs);
            e.tst(T2, T3);
        }
        let urgent = e.b_cond(Cc::Eq);
        e.add_x_shifted(T1.0, REGIONS[1], T1.0, 0);
        e.ldr_x(T2.0, RUNTIME, offset_of!(Runtime, bursts) as u32);
        e.add_x_shifted(T2.0, T2.0, T0.0, 5);
        e.ldp_vector(F0, F1, T1.0);
        e.stp_vector(F0, F1, T2.0);
        let done = e.add_imm(T0, T0, 1);
        debug_assert!(done, "a small number");
        e.str(T0, RUNTIME, waiting);
        Some([copies, other, full, urgent])
    }

    fn copy_burst(&mut self, address: R, regions: &[Region]) -> [Label; 2] {
        let address = w(address);
        let e = &mut self.e;
        e.imm(T1, regions[1].mask);
        e.and(T1, address, T1);
        e.imm(T2, regions[1].value);
        e.cmp(T1, T2);
        let other = e.b_cond(Cc::Ne);
        burst_offset(e, T1, address, regions[0].size);
        let code = self.avoid_code();
        let e = &mut self.e;
        burst_offset(e, T2, address, regions[1].size);
        e.add_x_shifted(T2.0, REGIONS[1], T2.0, 0);
        e.ldp_vector(F0, F1, T2.0);
        e.add_x_shifted(T1.0, REGIONS[0], T1.0, 0);
        e.stp_vector(F0, F1, T1.0);
        [other, code]
    }

    fn load(&mut self, d: R, region: usize, width: Width, signed: bool) {
        if d.is_float() {
            return self.e.load_float_at(s(d), REGIONS[region], T1);
        }
        self.e
            .load_at(w(d), REGIONS[region], T1, width.bytes(), signed);
    }

    fn store(&mut self, value: Operand, region: usize, width: Width) {
        if let (Operand::Reg(r), Width::Word) = (value, width)
            && r.is_float()
        {
            return self.e.store_float_at(s(r), REGIONS[region], T1);
        }
        let value = self.reg(value, T3);
        self.e.store_at(value, REGIONS[region], T1, width.bytes());
    }

    fn stay(&mut self, base: R, (index, region): (usize, &Region), before: u32, code: bool) {
        let e = &mut self.e;
        let start = if before == 0 { T1 } else { T2 };
        if before != 0 {
            let done = e.add_imm(T2, T1, before.wrapping_neg());
            debug_assert!(done, "a small number");
        }
        if code {
            let bits = region.size.ilog2() - CodeMap::PAGE_SHIFT;
            e.field(T3, start, CodeMap::PAGE_SHIFT, bits);
            e.ldrh_at(T3, PAGES, T3);
        }
        // Less than what fits, for the sake of a constant.
        let last = region.size - if region.size > 4096 { 4096 } else { NEAR };
        if !e.cmp_imm(start, last) {
            e.imm(W(FAR), last);
            e.cmp(start, W(FAR));
        }
        let mut cc = Cc::Ls;
        if code {
            e.and_is_zero(T3, cc);
            cc = Cc::Eq;
        }
        let base = u32::from(base.0);
        e.add_x_shifted(base, REGIONS[index], start.0, 0);
        e.csel_x(base, base, ZERO.0, cc);
    }

    fn strays(&mut self, base: R) -> Label {
        self.e.cbz_x(base.0.into())
    }

    fn load_near(&mut self, d: R, (base, offset): (R, u32), width: Width, signed: bool) {
        let base = base.0.into();
        if d.is_float() {
            return self.e.load_float_near(s(d), base, offset);
        }
        self.e.load_near(w(d), base, offset, width.bytes(), signed);
    }

    fn store_near(&mut self, value: Operand, (base, offset): (R, u32), width: Width) {
        let base = base.0.into();
        if let (Operand::Reg(r), Width::Word) = (value, width)
            && r.is_float()
        {
            return self.e.store_float_near(s(r), base, offset);
        }
        let value = self.reg(value, T3);
        self.e.store_near(value, base, offset, width.bytes());
    }

    fn call(&mut self, function: Function) {
        let budget = offset_of!(Runtime, budget) as u32;
        let e = &mut self.e;
        e.str(BUDGET, RUNTIME, budget);
        e.mov_x(0, RUNTIME);
        e.ldr_x(FAR, RUNTIME, Runtime::offset(function));
        e.blr(FAR);
        e.ldr(BUDGET, RUNTIME, budget);
        if self.masks {
            e.ldr(FIRST_MASK, RUNTIME, offset_of!(Runtime, first_mask) as u32);
        }
    }

    fn bind(&mut self, label: Label) {
        self.e.bind(label, self.origin.gap(label));
    }

    fn jump(&mut self, to: u32) {
        let from = self.origin.at(self.e.len());
        self.e.b_by((to / 4).wrapping_sub(from));
    }

    fn jump_to_result(&mut self) {
        self.e.br(T0.0);
    }

    fn spend(&mut self, cycles: u32) -> Label {
        if cycles < 4096 {
            self.e.subs_imm(BUDGET, BUDGET, cycles);
        } else {
            self.e.imm(T2, cycles);
            self.e.subs(BUDGET, BUDGET, T2);
        }
        self.e.b_cond(Cc::Le)
    }

    fn charge(&mut self, cycles: i32) {
        if !self.e.add_imm(BUDGET, BUDGET, cycles.wrapping_neg() as u32) {
            self.e.imm(T2, cycles as u32);
            self.e.subs(BUDGET, BUDGET, T2);
        }
    }

    fn expect_time(&mut self, cycles: u32) -> Label {
        if !self.e.cmp_imm(BUDGET, cycles) {
            self.e.imm(T2, cycles);
            self.e.cmp(BUDGET, T2);
        }
        self.e.b_cond(Cc::Lt)
    }

    fn jump_to_target(&mut self, context: u32, shift: u32) -> Label {
        const {
            assert!(offset_of!(Target, pc) == 0 && offset_of!(Target, context) == 4);
        };
        let e = &mut self.e;
        e.field(T1, T0, shift, TARGETS.ilog2());
        if scatter(context) != 0 {
            e.imm(T2, scatter(context));
            e.eor(T1, T1, T2);
        }
        e.ldr_x(2, RUNTIME, offset_of!(Runtime, targets) as u32);
        e.add_x_shifted(2, 2, 1, size_of::<Target>().ilog2());
        e.ldr_x(3, 2, 0);
        e.ldr_x(FAR, 2, offset_of!(Target, code) as u32);
        // Whatever put the address in T0 cleared the high half.
        e.high_half(0, context);
        e.cmp_x(3, 0);
        let missing = e.b_cond(Cc::Ne);
        e.br(FAR);
        missing
    }
}

impl Asm {
    fn widen(&mut self, d: S, from: Operand) {
        if from == Operand::Imm(0) {
            return self.e.zero_wide(d);
        }
        let from = self.number(from, d);
        self.e.fp(Fp::Widen, d, from);
    }

    fn read(&mut self, d: R, base: u32, offset: u32) {
        if d.is_float() {
            self.e.ldr_float(s(d), base, offset);
        } else {
            self.e.ldr(w(d), base, offset);
        }
    }

    fn write(&mut self, from: R, base: u32, offset: u32) {
        if from.is_float() {
            self.e.str_float(s(from), base, offset);
        } else {
            self.e.str(w(from), base, offset);
        }
    }
}

/// FPCR for a mode. NaNs always have one form.
pub(crate) fn control_for(mode: FloatMode) -> u32 {
    1 << 25 | u32::from(mode.flush) << 24 | if mode.toward_zero { 3 << 22 } else { 0 }
}

/// FPCR.
#[allow(unsafe_code, reason = "Rust has no name for this register")]
pub(crate) fn control() -> u32 {
    let control: u64;
    // SAFETY: only reads.
    unsafe { std::arch::asm!("mrs {}, fpcr", out(reg) control, options(nomem, nostack)) };
    control as u32
}

/// Set FPCR.
#[allow(unsafe_code, reason = "Rust has no name for this register")]
pub(crate) unsafe fn set_control(control: u32) {
    // SAFETY: the caller restores what Rust expects.
    unsafe { std::arch::asm!("msr fpcr, {}", in(reg) u64::from(control), options(nostack)) };
}

/// Make the instruction side see what the data side wrote.
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "cache maintenance")]
pub(crate) unsafe fn synchronize(_written: *mut u8, start: *mut u8, len: usize) {
    unsafe extern "C" {
        fn sys_icache_invalidate(start: *mut std::ffi::c_void, len: usize);
    }
    // SAFETY: the caller passes mapped memory.
    unsafe { sys_icache_invalidate(start.cast(), len) };
}

/// Make the instruction side see what the data side wrote.
#[cfg(not(target_os = "macos"))]
#[allow(unsafe_code, reason = "cache maintenance")]
pub(crate) unsafe fn synchronize(written: *mut u8, run: *mut u8, len: usize) {
    use std::arch::asm;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    // Processors can mix cores whose lines differ, and move us between them.
    static DATA: AtomicUsize = AtomicUsize::new(usize::MAX);
    static INSTRUCTION: AtomicUsize = AtomicUsize::new(usize::MAX);
    let least = |seen: &AtomicUsize, now: usize| seen.fetch_min(now, Relaxed).min(now);
    let types: usize;
    // SAFETY: reads the cache line sizes, which user code may always do.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) types, options(nomem, nostack)) };
    let data = least(&DATA, 4 << (types >> 16 & 15));
    let instruction = least(&INSTRUCTION, 4 << (types & 15));
    let lines = |start: *mut u8, size: usize| {
        let start = start as usize;
        (start & !(size - 1)..start + len).step_by(size)
    };
    // SAFETY: cache maintenance of memory that the caller owns.
    unsafe {
        for line in lines(written, data) {
            asm!("dc cvau, {}", in(reg) line, options(nostack));
        }
        asm!("dsb ish", options(nostack));
        for line in lines(run, instruction) {
            asm!("ic ivau, {}", in(reg) line, options(nostack));
        }
        asm!("dsb ish", "isb", options(nostack));
    }
}
