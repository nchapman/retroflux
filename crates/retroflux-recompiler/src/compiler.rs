//! Finds, links, runs and discards blocks. Knows nothing about host code.

#![allow(
    unsafe_code,
    reason = "generated code calls back with pointers that `run` made"
)]

use crate::CodeMap;
use crate::direct;
use crate::float::{FloatMode, FloatOp};
use crate::ir::{At, Block, Builder, Next, Op};
use crate::memory::{Code, Refused};
use crate::miss::{Kept, Kind, Miss, Misses};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;

/// A range of guest addresses backed by plain host memory.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    /// Addresses belong to it if `address & mask == value`. No address can
    /// belong to two regions. It has no bits below `size`.
    pub mask: u32,
    /// See `mask`, which has every bit that is set here.
    pub value: u32,
    /// Bytes in the region, a power of two of at least 16, or 256 if it holds
    /// code. Its addresses repeat every `size`.
    pub size: u32,
    /// Whether code can run from it. Its writes go through a [`CodeMap`].
    pub holds_code: bool,
}

impl Region {
    pub(crate) fn contains(&self, address: u32) -> bool {
        address & self.mask == self.value
    }

    /// Whether [`crate::Builder::prefetch`] needs no machine for `address`.
    pub(crate) fn can_prefetch(&self, address: u32) -> bool {
        address & 3 == 0 && self.contains(address)
    }

    /// The offset of what is at `address`, if code can be there.
    pub(crate) fn code_at(&self, address: u32) -> Option<u32> {
        (self.holds_code && self.contains(address)).then_some(address & (self.size - 1))
    }

    /// Contains nothing.
    const NONE: Self = Self {
        mask: 0,
        value: 1,
        size: 1,
        holds_code: false,
    };
}

/// Instructions that send 32 bytes from the second region to a device, as store
/// queues do. Generated code can keep those bytes and go on, and hand over
/// several at once with [`Machine::receive`]. The first region has to hold code.
#[derive(Clone, Copy, Debug)]
pub struct Burst {
    /// What [`crate::Builder::prefetch`] sends if `address & mask == value`.
    /// It names 32 bytes by their offset in the region, and its low bits do not
    /// matter. None of these addresses is in the first region.
    pub mask: u32,
    /// See `mask`.
    pub value: u32,
    /// Only if the first word has any of these bits. The machine is called at
    /// once for the others.
    pub needs: u32,
}

/// What a machine does with a [`Burst`], which lets generated code do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receives {
    /// It has to be called for each.
    Calls,
    /// What [`Machine::call`] would do depends on nothing but the bytes of the
    /// burst and of those before it, so [`Machine::receive`] can come later.
    Later,
    /// It writes any 32 bytes of the second region to the first, at the offset
    /// that the address has there. This goes for all addresses of the second
    /// region and whatever the first word is.
    Copies,
}

/// A branch to another block.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Branch {
    pub site: u32,
    /// Where it leads while there is no such block.
    pub home: u32,
    /// For one that does not reach everything: where the branch at `home` goes
    /// meanwhile. That one does.
    pub over: Option<u32>,
}

/// By which site generated code left, and what comes next, in one number. The
/// code says so itself, because the runtime would have to look it up in memory
/// that left the caches long ago.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Out(pub u32);

impl Out {
    /// Not by a site. Then the runtime has said the rest.
    const ELSEWHERE: Self = Self(0);

    pub fn new(site: u32, next: Next) -> Self {
        let next = match next {
            Next::Run => 1,
            Next::Interpret => 2,
            Next::Finish => 3,
        };
        Self(site << 2 | next)
    }

    fn get(self) -> Option<(u32, Next)> {
        let next = match self.0 & 3 {
            0 => return None,
            1 => Next::Run,
            2 => Next::Interpret,
            _ => Next::Finish,
        };
        Some((self.0 >> 2, next))
    }
}

/// How generated code can leave.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Way {
    /// Where the branch is that can go straight to another block, if any.
    pub branch: Option<Branch>,
    /// Without an address, if that is computed.
    pub to: At,
    pub next: Next,
}

/// What generated code can reach directly.
#[derive(Clone, Debug)]
pub struct Layout {
    /// Guest registers, of 32 bits each. At most 128. Put the busiest
    /// first: ARM64 stores the first 64 in pairs.
    pub slots: usize,
    /// Lines of the instruction cache, if blocks should time it with
    /// [`Builder::fetch`]. At most 512.
    pub lines: usize,
    /// At most two. Put the busiest first. Only the first can hold code.
    pub regions: Vec<Region>,
    /// What generated code may keep for later, if anything.
    pub burst: Option<Burst>,
    /// Bytes in the shortest instruction, a power of two of at most 16.
    pub shortest: u32,
    /// Whether to start only blocks that end by the deadline. The core
    /// interprets the rest of the way, which [`Next::Finish`] tells it.
    /// Otherwise the last block can go past it. Time that the machine adds
    /// with [`Clock::charge`] is not foreseen. [`crate::record`] also stops
    /// before instructions that take no time, if the time is up by then. A
    /// core that uses the [`Builder`] itself has to end the block there.
    pub exact: bool,
}

/// What generated code reaches without asking.
pub struct Parts<'a> {
    /// Every register that a block can name, by slot. Then one word for each
    /// line of the instruction cache.
    pub registers: &'a mut [u32],
    /// The memory behind each of `layout.regions`. Leave the rest empty, as
    /// with `&mut []`.
    pub regions: [&'a mut [u8]; 2],
    /// Compiled words of the region that holds code.
    pub code_map: &'a mut CodeMap,
}

/// A core, as generated code sees it.
///
/// A panic in any of these ends the process, because it cannot pass through
/// generated code.
pub trait Machine {
    /// Everything at once, so that getting one cannot move another. Mark it
    /// `#[inline]`: it is called often.
    ///
    /// Generated code keeps pointers into these. They must be the same memory
    /// for as long as one [`Compiler::run`] lasts, whatever the other methods
    /// do, so replacing it during a call panics.
    fn parts(&mut self) -> Parts<'_>;
    /// A read that missed its region. Return the low bytes of the result.
    ///
    /// `None` refuses: nothing happened, and the core will interpret the
    /// instruction, for example to raise an exception. The access needs a
    /// [`retry`](crate::Access::retry) for that. Without one it panics.
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32>;
    /// A write that missed its region or touches compiled code. `None` refuses,
    /// as for [`Self::load`].
    ///
    /// If this overwrites the running block, say with a transfer that the write
    /// starts, an access with a retry is repeated by the interpreter. So start
    /// such transfers later, as an event, or let them be harmless twice.
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()>;
    /// Whether to ask [`Self::simple_load`] and [`Self::simple_store`]. That makes
    /// accesses that they decline a little slower.
    const SIMPLE: bool = false;
    /// What [`Self::load`] would return at the cycle `now`, if nothing else
    /// comes of it. `None` asks that instead.
    ///
    /// This is for memory that cannot be a region, and for registers that only
    /// show something. It is asked first and costs much less, because generated
    /// code goes straight on. Bursts may still wait, and floating point may round
    /// as the guest's does, so depend on neither. Change nothing that
    /// [`Self::parts`] or [`Self::receives`] returns.
    #[inline]
    fn simple_load(&mut self, _now: u64, _address: u32, _width: u32, _note: u8) -> Option<u32> {
        None
    }
    /// The same for [`Self::store`]. Returns whether it is done. The memory
    /// must not hold code.
    #[inline]
    fn simple_store(&mut self, _now: u64, _address: u32, _width: u32, _value: u32) -> bool {
        false
    }
    /// Whatever the core chose to leave to Rust with [`Builder::call`].
    fn call(&mut self, clock: &mut Clock<'_>, id: u32, arg: u32) -> u32;
    /// What to do with each [`Layout::burst`] now. Asked at the start and after
    /// every other method, and holds until the next one.
    #[inline]
    fn receives(&mut self) -> Receives {
        Receives::Calls
    }
    /// Take bursts, the oldest first. This comes before any other method, and
    /// before [`Compiler::run`] returns, so the machine sees everything in
    /// order. It must neither overwrite code nor need the time, and it must not
    /// touch the registers or regions in [`Self::parts`], which generated code may
    /// have used since.
    fn receive(&mut self, _bursts: &[[u8; 32]]) {
        unreachable!("only after `Receives::Later`");
    }
}

// Cycles that one run gets at most, however far away the deadline is.
const MOST_TIME: u64 = 1 << 30;

// What is left of the time once a block has to be the last.
const STOPPED: i32 = -(1 << 30);

/// Guest time during a call from generated code.
pub struct Clock<'a> {
    runtime: &'a mut Runtime,
    offset: u32,
}

impl<'a> Clock<'a> {
    pub(crate) fn new(runtime: &'a mut Runtime, offset: u32) -> Self {
        Self { runtime, offset }
    }

    /// The current cycle.
    #[inline]
    #[must_use]
    pub fn now(&self) -> u64 {
        self.runtime.now_at(self.offset)
    }

    /// Cycles from [`Self::now`] to the end of this run's budget, zero once
    /// it is spent or after [`Self::stop`]. Includes changes by [`Self::charge`].
    /// When skipping an idle loop, leave time for the rest of this block.
    #[inline]
    #[must_use]
    pub fn remaining(&self) -> u32 {
        (self.runtime.budget.max(0) as u32).saturating_sub(self.offset)
    }

    /// Spend more cycles than the block accounts for, or fewer.
    #[inline]
    pub fn charge(&mut self, cycles: i32) {
        self.runtime.budget = self.runtime.budget.saturating_sub(cycles);
    }

    // What was overwritten has to go before anything can enter it.
    #[inline(always)]
    pub(crate) fn stop_if_stale(&mut self, map: &CodeMap) {
        if map.is_stale() {
            self.stop();
        }
    }

    /// Leave generated code at the end of this block, whatever time remains.
    #[inline]
    pub fn stop(&mut self) {
        // Far below zero, so that no time given back later in the block makes
        // up for it. Moving the deadline too leaves the current cycle alone.
        let less = i64::from(self.runtime.budget) - i64::from(STOPPED);
        self.runtime.budget = STOPPED;
        self.runtime.deadline = self.runtime.deadline.wrapping_sub(less as u64);
    }
}

// Windows has its own convention for x86-64. Use one for every system there.
#[cfg(target_arch = "x86_64")]
macro_rules! callable {
    ($(fn $name:ident $(<$machine:ident, $bursts:ident>)? ($($arg:ident: $kind:ty),*) $(-> $result:ty)? $body:block)*) => {
        $(extern "sysv64" fn $name$(<$machine: Machine, const $bursts: bool>)?($($arg: $kind),*) $(-> $result)? $body)*
    };
    (type $name:ident = fn($($kind:ty),*) $(-> $result:ty)?) => {
        type $name = extern "sysv64" fn($($kind),*) $(-> $result)?;
    };
}
#[cfg(not(target_arch = "x86_64"))]
macro_rules! callable {
    ($(fn $name:ident $(<$machine:ident, $bursts:ident>)? ($($arg:ident: $kind:ty),*) $(-> $result:ty)? $body:block)*) => {
        $(extern "C" fn $name$(<$machine: Machine, const $bursts: bool>)?($($arg: $kind),*) $(-> $result)? $body)*
    };
    (type $name:ident = fn($($kind:ty),*) $(-> $result:ty)?) => {
        type $name = extern "C" fn($($kind),*) $(-> $result)?;
    };
}

callable!(type LoadFn = fn(*mut Runtime, u32, u32) -> u32);
callable!(type StoreFn = fn(*mut Runtime, u32, u32, u32));
callable!(type CallFn = fn(*mut Runtime, u32, u32, u32) -> u32);
callable!(type MissFn = fn(*mut Runtime, u32) -> usize);
callable!(type DivideFn = fn(*mut Runtime, u32, u32) -> u32);
callable!(type MulAddFn = fn(*mut Runtime, u32, u32, u32) -> u32);

/// Shared with generated code, which knows these offsets.
#[repr(C)]
pub(crate) struct Runtime {
    pub budget: i32,
    // Where generated code left, and how.
    pub pc: u32,
    pub context: u32,
    pub site: Out,
    pub next: Next,
    pub deadline: u64,
    pub load: LoadFn,
    pub store: StoreFn,
    pub call: CallFn,
    pub miss: MissFn,
    divide: [DivideFn; 2],
    mul_add: [MulAddFn; 2],
    // The mask of the first region, and the two lowest bits, for hosts that
    // keep it in a register.
    pub first_mask: u32,
    // How the host computes now, by `FloatMode::number`, and the register
    // that says so for each. The first is what Rust expects.
    pub mode: u32,
    pub controls: [u32; FloatMode::COUNT],
    pub targets: *const Target,
    // How many bursts wait there, or `CLOSED`.
    pub waiting: u32,
    pub bursts: *mut [u8; 32],
    // Of generated code, while it runs.
    pub stack: *mut u32,
    // For misses.
    code: Region,
    pub misses: *const Misses,
    pub base: usize,
    pub left: usize,
    machine: *mut c_void,
    pub registers: *mut u32,
    pub regions: [*mut u8; 2],
    pub pages: *const u8,
    // Lengths of what these lead to.
    words: usize,
    sizes: [usize; 2],
    // How much memory the pages stand for.
    follows: usize,
}

impl Runtime {
    #[cfg(generates)]
    pub(crate) fn offset(function: crate::emit::Function) -> u32 {
        use crate::emit::Function;
        use std::mem::{offset_of, size_of};
        let offset = match function {
            Function::Load => offset_of!(Self, load),
            Function::Store => offset_of!(Self, store),
            Function::Call => offset_of!(Self, call),
            Function::Miss => offset_of!(Self, miss),
            Function::Divide { signed } => {
                offset_of!(Self, divide) + usize::from(signed) * size_of::<DivideFn>()
            }
            Function::MulAdd { flush } => {
                offset_of!(Self, mul_add) + usize::from(flush) * size_of::<MulAddFn>()
            }
        };
        offset as u32
    }

    /// Have the host compute as Rust expects, if generated code changed that.
    /// Takes the values that computations will use, so that none can move to
    /// before this.
    #[inline(always)]
    fn compute_as_usual<const N: usize>(&mut self, values: [u32; N]) -> [u32; N] {
        if self.mode == 0 {
            return values;
        }
        self.mode = 0;
        crate::memory::set_control(self.controls[0], values)
    }

    // Hand over what generated code kept, before the machine does anything else.
    #[inline(always)]
    fn deliver<M: Machine>(&mut self, machine: &mut M) {
        let count = std::mem::take(&mut self.waiting);
        if (1..=MOST_BURSTS).contains(&count) {
            // SAFETY: generated code wrote so many, to memory that `enter` lent
            // for as long as it runs. Nothing writes there during this call.
            let bursts = unsafe { std::slice::from_raw_parts(self.bursts, count as usize) };
            machine.receive(bursts);
        }
    }

    // Before generated code goes on.
    #[inline(always)]
    fn collect<M: Machine>(&mut self, machine: &mut M) {
        self.waiting = match machine.receives() {
            Receives::Later => 0,
            Receives::Calls => CLOSED,
            Receives::Copies => COPIES,
        };
    }

    pub(crate) fn now(&self) -> u64 {
        self.deadline.wrapping_sub_signed(i64::from(self.budget))
    }

    #[inline(always)]
    pub(crate) fn now_at(&self, offset: u32) -> u64 {
        // An earlier refund can put the start of the block before cycle zero.
        self.now().wrapping_add(offset.into())
    }
}

/// More than this do not wait at once.
pub(crate) const MOST_BURSTS: u32 = 32;
// None may, and none do.
const CLOSED: u32 = MOST_BURSTS + 1;
// Nor here, where they go straight to the first region.
pub(crate) const COPIES: u32 = MOST_BURSTS + 2;

/// Where to find the block for an address that was computed. Hosts with 64 bits
/// compare the first two at once.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub(crate) struct Target {
    pub pc: u32,
    pub context: u32,
    pub code: usize,
}

impl Target {
    fn new(at: At, code: usize) -> Self {
        let At { pc, context } = at;
        Self { pc, context, code }
    }

    fn at(&self) -> At {
        At {
            pc: self.pc,
            context: self.context,
        }
    }
}

// Code this many instructions apart shares an entry, and only entries in use take
// room in the caches.
pub(crate) const TARGETS: usize = 65536;

/// Said when a machine breaks the rule on [`Machine::load`].
pub(crate) const REFUSED: &str = "a machine refused an access that was recorded without a retry";

// Many times what a game has in use.
const MOST_BLOCKS: usize = 1 << 16;
/// When to generate code for a block.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// Never before it ran so many times. About half of all blocks run only a
    /// few times, which takes less than generating them does.
    pub least: u32,
    /// Always after it ran so many times.
    pub most: u32,
    /// In between, generate one operation in so many cycles of guest time. New
    /// code comes in bursts, and this spreads them.
    pub cycles: u32,
}

impl Patience {
    /// Generate code at once.
    pub const NONE: Self = Self {
        least: 0,
        most: 0,
        cycles: 1,
    };
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            least: 4,
            most: 64,
            cycles: 128,
        }
    }
}

// How many operations' worth of time can be saved up.
const MOST_CREDIT: u32 = 4096;
// Room for thousands of blocks that did not run often enough yet.
const MOST_OPERATIONS: usize = 1 << 17;

/// An entry that is not in use. The guest can go to any address at all, so this
/// has to be one that belongs in another entry.
fn vacant(index: usize, shift: u32) -> Target {
    Target::new(At::from(u32::from(index == 0) << shift), 0)
}

fn no_targets(shift: u32) -> Box<[Target]> {
    (0..TARGETS).map(|index| vacant(index, shift)).collect()
}

/// What a context adds to the index of a target. Nothing for the first.
pub(crate) fn scatter(context: u32) -> u32 {
    context.wrapping_mul(0x9e37_79b1) >> (32 - TARGETS.ilog2())
}

/// Generated code computes the same.
pub(crate) fn target_index(at: At, shift: u32) -> usize {
    ((at.pc >> shift) as usize & (TARGETS - 1)) ^ scatter(at.context) as usize
}

/// The last cycle of a block that an access can happen at.
pub(crate) const LAST_CLOCK: u32 = 0xffff;

/// Packs what a call needs to know about an access into one argument.
pub(crate) fn describe(access: &crate::Access) -> u32 {
    access.width.bytes() | u32::from(access.note) << 8 | access.clock << 16
}

/// What has to hold before generated code goes on after a call.
#[inline(always)]
fn return_to_code<M: Machine, const BURSTS: bool>(machine: &mut M, mut clock: Clock<'_>) {
    // First, because this may change the machine too.
    if BURSTS {
        clock.runtime.collect(machine);
    }
    let map = checked_map(machine.parts(), clock.runtime);
    clock.stop_if_stale(map);
}

// Even a simple access can move the memory behind these pointers. Generated
// code keeps them in registers and checks no lengths.
#[inline(always)]
fn checked_map<'a>(parts: Parts<'a>, runtime: &Runtime) -> &'a mut CodeMap {
    // Without a branch for each, because this follows every call.
    let differs = |memory: *const u8, size: usize, was: *const u8, had: usize| {
        (memory as usize ^ was as usize) | (size ^ had)
    };
    let registers = parts.registers;
    let mut moved = differs(
        registers.as_ptr().cast(),
        registers.len(),
        runtime.registers.cast(),
        runtime.words,
    );
    for (i, memory) in parts.regions.iter().enumerate() {
        let (was, had) = (runtime.regions[i], runtime.sizes[i]);
        moved |= if memory.is_empty() {
            had
        } else {
            differs(memory.as_ptr(), memory.len(), was, had)
        };
    }
    let map = parts.code_map;
    moved |= differs(
        map.pages().as_ptr(),
        map.size(),
        runtime.pages,
        runtime.follows,
    );
    assert!(moved == 0, "a machine replaced its memory while it ran");
    map
}

callable! {
fn load<M, BURSTS>(runtime: *mut Runtime, address: u32, about: u32) -> u32 {
    // SAFETY: `run` made the runtime and its machine pointer from exclusive
    // borrows of these types, which last until generated code returns.
    let (machine, runtime) = unsafe { (&mut *(*runtime).machine.cast::<M>(), &mut *runtime) };
    if M::SIMPLE {
        let now = runtime.now_at(about >> 16);
        if let Some(value) = machine.simple_load(now, address, about & 0xff, (about >> 8) as u8) {
            checked_map(machine.parts(), runtime);
            return value;
        }
    }
    let [address] = runtime.compute_as_usual([address]);
    if BURSTS {
        runtime.deliver(machine);
    }
    let mut clock = Clock {
        runtime,
        offset: about >> 16,
    };
    let value = machine.load(&mut clock, address, about & 0xff, (about >> 8) as u8);
    return_to_code::<M, BURSTS>(machine, clock);
    value.expect(REFUSED)
}

fn store<M, BURSTS>(runtime: *mut Runtime, address: u32, about: u32, value: u32) {
    // SAFETY: as for `load`.
    let (machine, runtime) = unsafe { (&mut *(*runtime).machine.cast::<M>(), &mut *runtime) };
    if M::SIMPLE {
        let now = runtime.now_at(about >> 16);
        if machine.simple_store(now, address, about & 0xff, value) {
            checked_map(machine.parts(), runtime);
            return;
        }
    }
    let [address, value] = runtime.compute_as_usual([address, value]);
    if BURSTS {
        runtime.deliver(machine);
    }
    let mut clock = Clock {
        runtime,
        offset: about >> 16,
    };
    let done = machine.store(&mut clock, address, about & 0xff, value);
    return_to_code::<M, BURSTS>(machine, clock);
    done.expect(REFUSED);
}

fn call<M, BURSTS>(runtime: *mut Runtime, id: u32, offset: u32, arg: u32) -> u32 {
    // SAFETY: as for `load`.
    let (machine, runtime) = unsafe { (&mut *(*runtime).machine.cast::<M>(), &mut *runtime) };
    let [arg] = runtime.compute_as_usual([arg]);
    if BURSTS {
        runtime.deliver(machine);
    }
    let mut clock = Clock { runtime, offset };
    let value = machine.call(&mut clock, id, arg);
    return_to_code::<M, BURSTS>(machine, clock);
    value
}

// An access that generated code could not do, with the registers that matter on
// the stack. Returns where to go on.
fn miss<M, BURSTS>(runtime: *mut Runtime, number: u32) -> usize {
    if M::SIMPLE {
        // SAFETY: as for `load`.
        let (machine, runtime) = unsafe { (&mut *(*runtime).machine.cast::<M>(), &mut *runtime) };
        // SAFETY: `run` made this from what the compiler keeps, which nothing
        // changes before generated code returns.
        let miss = unsafe { &*runtime.misses }.get(number);
        if miss_simply(machine, runtime, miss) {
            checked_map(machine.parts(), runtime);
            return runtime.base + miss.back as usize;
        }
    }
    miss_fully::<M, BURSTS>(runtime, number)
}

}

/// Returns whether that did it.
#[inline(always)]
fn miss_simply<M: Machine>(machine: &mut M, runtime: &Runtime, miss: &Miss) -> bool {
    // SAFETY: that is where generated code left it, which waits for us.
    let address = unsafe { read(miss.address, runtime.stack) };
    let again = miss.again.as_ref();
    if again.is_some_and(|again| address & again.low != 0) {
        return false;
    }
    let now = runtime.now_at(miss.about >> 16);
    let (width, note) = (miss.about & 0xff, (miss.about >> 8) as u8);
    if let Kind::Store { value } = miss.kind {
        // SAFETY: as above.
        let value = unsafe { read(value, runtime.stack) };
        return machine.simple_store(now, address, width, value);
    }
    if again.is_some_and(|again| again.loads) {
        return false;
    }
    let Some(value) = machine.simple_load(now, address, width, note) else {
        return false;
    };
    // Look again at what to do with it. To keep that meanwhile would mean to
    // save more registers, which takes longer than a simple access.
    if let Kind::Load {
        to: Some(to),
        signed,
        width,
    } = miss.kind
    {
        // SAFETY: the generator chose a word on its stack for this.
        unsafe {
            runtime
                .stack
                .add(to as usize)
                .write(width.extend(value, signed))
        };
    }
    true
}

// Most machines have no bursts, and calls are frequent. So those that have none
// do not look for any.
fn functions<M: Machine, const BURSTS: bool>() -> (LoadFn, StoreFn, CallFn, MissFn) {
    (
        load::<M, BURSTS>,
        store::<M, BURSTS>,
        call::<M, BURSTS>,
        miss::<M, BURSTS>,
    )
}

callable! {
// For hosts that round the product too.
fn mul_add_flushed(runtime: *mut Runtime, a: u32, b: u32, c: u32) -> u32 {
    // SAFETY: `run` made the runtime.
    let args = unsafe { &mut *runtime }.compute_as_usual([a, b, c]);
    FloatMode { toward_zero: false, flush: true }.apply(FloatOp::MulAdd, args)
}

fn mul_add(runtime: *mut Runtime, a: u32, b: u32, c: u32) -> u32 {
    // SAFETY: `run` made the runtime.
    let args = unsafe { &mut *runtime }.compute_as_usual([a, b, c]);
    FloatMode::default().apply(FloatOp::MulAdd, args)
}

// For hosts that cannot divide. `Int::divide` defines the odd cases.
fn divide_unsigned(_runtime: *mut Runtime, a: u32, b: u32) -> u32 {
    a.checked_div(b).unwrap_or(0)
}

fn divide_signed(_runtime: *mut Runtime, a: u32, b: u32) -> u32 {
    if b == 0 { 0 } else { (a as i32).wrapping_div(b as i32) as u32 }
}
}

/// # Safety
/// `stack` has to be that of the generated code that left the value there, and
/// that has to wait.
#[inline(always)]
unsafe fn read(kept: Kept, stack: *const u32) -> u32 {
    match kept {
        Kept::Known(n) => n,
        // SAFETY: the generator chose a word on it.
        Kept::Word(n) => unsafe { stack.add(n as usize).read() },
    }
}

// Finds everything out once more, so that `miss` has nothing to keep for it.
#[inline(never)]
fn miss_fully<M: Machine, const BURSTS: bool>(runtime: *mut Runtime, number: u32) -> usize {
    // SAFETY: as in `miss`, which calls this last.
    let (machine, runtime) = unsafe { (&mut *(*runtime).machine.cast::<M>(), &mut *runtime) };
    // SAFETY: as in `miss`.
    let misses = unsafe { &*runtime.misses };
    let miss = misses.get(number);
    // SAFETY: as in `miss_simply`.
    let values = unsafe {
        let value = match miss.kind {
            Kind::Load { .. } => 0,
            Kind::Store { value } => read(value, runtime.stack),
        };
        [read(miss.address, runtime.stack), value]
    };
    let stack = runtime.stack;
    let again = miss.again.as_ref();
    let (width, note) = (miss.about & 0xff, (miss.about >> 8) as u8);
    let [address, value] = runtime.compute_as_usual(values);
    if BURSTS {
        runtime.deliver(machine);
    }
    let mut refused = again.is_some_and(|again| {
        let computed = matches!(miss.address, Kept::Word(_));
        let load = matches!(miss.kind, Kind::Load { .. });
        let itself = || {
            let offset = runtime.code.code_at(address);
            offset.is_some_and(|offset| misses.in_block(again, offset))
        };
        load && again.loads || computed && address & again.low != 0 || !load && itself()
    });
    if !refused {
        let mut clock = Clock {
            runtime,
            offset: miss.about >> 16,
        };
        match miss.kind {
            Kind::Load {
                to,
                signed,
                width: size,
            } => {
                let value = machine.load(&mut clock, address, width, note);
                refused = value.is_none();
                if let (Some(to), Some(value)) = (to, value) {
                    // SAFETY: as in `miss_simply`.
                    unsafe { stack.add(to as usize).write(size.extend(value, signed)) };
                }
            }
            Kind::Store { .. } => {
                // Only an access with a retry can do anything about it.
                if again.is_some() {
                    machine.parts().code_map.listen();
                }
                refused = machine.store(&mut clock, address, width, value).is_none();
                if let Some(again) = again {
                    let written = machine.parts().code_map.heard();
                    refused |= written.iter().any(|&at| misses.in_block(again, at));
                }
            }
        }
        assert!(!refused || again.is_some(), "{REFUSED}");
        return_to_code::<M, BURSTS>(machine, clock);
    }
    if let (true, Some(again)) = (refused, again) {
        let registers = machine.parts().registers;
        for &(slot, kept) in misses.writes(again) {
            // SAFETY: as in `miss_simply`.
            registers[usize::from(slot)] = unsafe { read(kept, stack) };
        }
        runtime.budget = runtime.budget.wrapping_sub(again.cost as i32);
        (runtime.pc, runtime.context) = (again.at.pc, again.at.context);
        (runtime.site, runtime.next) = (Out::ELSEWHERE, Next::Interpret);
        return runtime.left;
    }
    runtime.base + miss.back as usize
}

/// Where a block stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left {
    /// The guest address to go on from.
    pub pc: u32,
    /// The [context](At::context) there.
    pub context: u32,
    /// The cycle at that point. It can be past the deadline, unless the layout
    /// is [`exact`](Layout::exact).
    pub now: u64,
    /// What to do there.
    pub next: Next,
}

impl Left {
    /// Both parts of where to go on from.
    #[must_use]
    pub fn at(&self) -> At {
        At {
            pc: self.pc,
            context: self.context,
        }
    }
}

/// Counts for tuning. They never influence execution.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Blocks recorded.
    pub recorded: u64,
    /// Blocks generated.
    pub blocks: u64,
    /// Addresses that the core chose to interpret.
    pub declined: u64,
    /// Blocks discarded because their source changed.
    pub discarded: u64,
    /// Times that the whole cache was emptied.
    pub emptied: u64,
    /// Entries from Rust into generated code.
    pub runs: u64,
}

/// What to do at an address.
enum Body {
    /// The core will interpret from here.
    Declined,
    /// Go through the operations.
    Recorded(Box<Recorded>),
    /// Where its code is.
    Generated(u32),
}

#[derive(Default)]
struct Recorded {
    block: Block,
    // How often it ran. None: there can be no code for it.
    runs: Option<u32>,
    // Which of its operations missed their region meanwhile.
    missed: Vec<bool>,
}

// Most blocks are shorter. If every one kept the memory of the longest that was
// ever there, `MOST_OPERATIONS` would limit nothing.
const MOST_KEPT: usize = 64;

fn small(recorded: Box<Recorded>) -> Option<Box<Recorded>> {
    (recorded.block.room() <= MOST_KEPT && recorded.missed.capacity() <= MOST_KEPT)
        .then_some(recorded)
}

/// Small, for every run looks at one.
struct Compiled {
    at: At,
    body: Body,
    // The most cycles that it can take.
    longest: u32,
    sources: Vec<(u32, u32)>,
    // See `Block::read`.
    read: Vec<u32>,
    // Sites that jump straight here.
    incoming: Vec<u32>,
}

/// One of the ways out of generated code, by number.
struct Site {
    way: Way,
    linked: bool,
}

/// Generated code for one machine.
pub struct Compiler {
    code: Code,
    layout: Layout,
    blocks: Vec<Compiled>,
    by_start: HashMap<At, u32, Spread>,
    by_page: HashMap<u32, Vec<u32>, Spread>,
    sites: Vec<Site>,
    targets: Box<[Target]>,
    // Whether any block computes with floating point.
    has_floats: bool,
    patience: Patience,
    // How many operations we may generate now, and since when.
    credit: u32,
    credited: u64,
    // Recorded blocks that may still be there, the oldest first, and how many
    // operations they have.
    recorded: VecDeque<u32>,
    operations: usize,
    // Results of the operations in one of them.
    values: Vec<u32>,
    // For generated code, see `Burst`.
    bursts: Box<[[u8; 32]]>,
    stats: Stats,
    // Both kept for the memory they have. A block takes several pieces, and
    // getting them took longer than recording it.
    builder: Builder,
    #[allow(clippy::vec_box, reason = "blocks have them in boxes")]
    spare: Vec<Box<Recorded>>,
    // How often blocks had to go because a word changed.
    changes: HashMap<u32, u32, Spread>,
}

/// A constant that changed so often is read instead. That must make no
/// difference to the guest, for a loaded state does not tell what changed.
const OFTEN: u32 = 16;

/// Addresses are already distinct. Spread them without the cost of `SipHash`.
#[derive(Clone, Copy, Default)]
struct Spread;

#[derive(Default)]
struct Spreader(u64);

impl std::hash::BuildHasher for Spread {
    type Hasher = Spreader;
    fn build_hasher(&self) -> Spreader {
        Spreader(0)
    }
}

impl std::hash::Hasher for Spreader {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u32(byte.into());
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0 ^ n)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(20);
    }
}

impl Compiler {
    /// `None` if we cannot generate code for this host, or it does not let us.
    ///
    /// # Panics
    /// If the layout breaks a limit documented on [`Layout`].
    #[must_use]
    pub fn new(layout: Layout) -> Option<Self> {
        assert!(layout.slots <= 128, "too many registers");
        assert!(layout.lines <= 512, "too many lines");
        assert!(layout.regions.len() <= 2, "too many regions");
        for (i, region) in layout.regions.iter().enumerate() {
            let least = if region.holds_code { 256 } else { 16 };
            assert!(region.size.is_power_of_two() && region.size >= least);
            assert!(!region.holds_code || i == 0, "code outside region 0");
            assert!(
                region.mask & (region.size - 1) == 0,
                "a mask with bits below the size"
            );
            assert!(
                region.value & !region.mask == 0,
                "a region that no address belongs to"
            );
        }
        if let Some(burst) = layout.burst {
            let [first, from] = layout.regions[..] else {
                panic!("bursts come from a second region");
            };
            assert!(from.size >= 32, "no room for a burst");
            // Then it has room as well, and copies can look at the code map.
            assert!(first.holds_code, "bursts need code in the first region");
            assert!(burst.value & !burst.mask == 0, "a burst without an address");
            assert!(
                (burst.value ^ first.value) & burst.mask & first.mask != 0,
                "a burst from the first region"
            );
        }
        if let [a, b] = layout.regions[..] {
            assert!(
                (a.value ^ b.value) & a.mask & b.mask != 0,
                "two regions share addresses"
            );
        }
        let shortest = layout.shortest;
        assert!(shortest.is_power_of_two() && shortest <= 16);
        Code::new(16 << 20).map(|code| Self::within(code, layout))
    }

    pub(crate) fn within(code: Code, layout: Layout) -> Self {
        Self {
            code,
            targets: no_targets(layout.shortest.ilog2()),
            layout,
            blocks: Vec::new(),
            by_start: HashMap::default(),
            by_page: HashMap::default(),
            sites: Vec::new(),
            has_floats: false,
            patience: Patience::default(),
            credit: MOST_CREDIT,
            credited: 0,
            recorded: VecDeque::new(),
            operations: 0,
            values: Vec::new(),
            bursts: vec![[0; 32]; MOST_BURSTS as usize].into(),
            stats: Stats::default(),
            spare: Vec::new(),
            builder: Builder::default(),
            changes: HashMap::default(),
        }
    }

    /// Counts since the start.
    #[must_use]
    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Choose when to generate code. This never changes what the guest does or
    /// when, only how long that takes the host.
    pub fn set_patience(&mut self, patience: Patience) {
        self.patience = patience;
    }

    /// Discard everything, for example when guest memory was replaced.
    pub fn clear(&mut self, map: &mut CodeMap) {
        map.clear();
        self.code.clear();
        // Few of all entries are in use, and only blocks have any.
        for id in 0..self.blocks.len() {
            self.vacate(self.blocks[id].at);
        }
        for block in self.blocks.drain(..) {
            if let Body::Recorded(recorded) = block.body {
                self.spare.extend(small(recorded));
            }
        }
        self.by_start.clear();
        self.by_page.clear();
        self.sites.clear();
        self.recorded.clear();
        self.operations = 0;
        self.stats.emptied += 1;
    }

    /// Sum of the largest block buffers, including spares.
    #[cfg(test)]
    pub(crate) fn room(&self) -> usize {
        let used = self.blocks.iter().filter_map(|block| match &block.body {
            Body::Recorded(recorded) => Some(recorded),
            _ => None,
        });
        used.chain(&self.spare).map(|r| r.block.room()).sum()
    }

    // Have nothing go to the code for `at` by itself any more.
    fn vacate(&mut self, at: At) {
        let shift = self.layout.shortest.ilog2();
        let index = target_index(at, shift);
        if self.targets[index].at() == at {
            self.targets[index] = vacant(index, shift);
        }
    }

    /// Run guest code from `at` until about `deadline`.
    ///
    /// `translate` is called for a start that has not come up before. If it
    /// records nothing then the answer is to interpret, now and later. It may be
    /// called again right away, and then has to record the same.
    ///
    /// # Panics
    /// If the machine does not match the layout, or `translate` records a block
    /// that does not end in [`Builder::exit`] or [`Builder::interpret`].
    pub fn run<M: Machine>(
        &mut self,
        machine: &mut M,
        at: impl Into<At>,
        now: u64,
        deadline: u64,
        mut translate: impl FnMut(&mut M, &Builder),
    ) -> Left {
        let at = at.into();
        if machine.parts().code_map.is_stale() {
            self.discard(machine.parts().code_map);
        }
        let budget = deadline.saturating_sub(now).min(MOST_TIME) as i32;
        let (load, store, call, miss) = if self.layout.burst.is_some() {
            functions::<M, true>()
        } else {
            functions::<M, false>()
        };
        let mut runtime = Runtime {
            budget,
            pc: at.pc,
            site: Out::ELSEWHERE,
            context: at.context,
            next: Next::Run,
            deadline: now + u64::from(budget.unsigned_abs()),
            load,
            store,
            call,
            miss,
            divide: [divide_unsigned, divide_signed],
            mul_add: [mul_add, mul_add_flushed],
            first_mask: self.layout.regions.first().map_or(0, |r| r.mask | 3),
            mode: 0,
            controls: [0; FloatMode::COUNT],
            targets: std::ptr::null(),
            waiting: CLOSED,
            bursts: std::ptr::null_mut(),
            stack: std::ptr::null_mut(),
            code: self.layout.regions.first().copied().unwrap_or(Region::NONE),
            misses: std::ptr::null(),
            base: 0,
            left: 0,
            machine: std::ptr::null_mut(),
            registers: std::ptr::null_mut(),
            regions: [std::ptr::null_mut(); 2],
            pages: std::ptr::null(),
            words: 0,
            sizes: [0; 2],
            follows: 0,
        };
        let mut is_first = true;
        loop {
            let at = At {
                pc: runtime.pc,
                context: runtime.context,
            };
            if let Some(code) = self.find(at) {
                self.enter(&mut runtime, machine, code);
                if runtime.next != Next::Run || runtime.budget <= 0 {
                    break;
                }
                is_first = false;
                continue;
            }
            let mut block = match self.by_start.get(&at) {
                Some(&block) => block,
                None if is_first => self.record(at, machine, &mut translate),
                // Anything new is for the core to record.
                None => break,
            };
            is_first = false;
            if let Body::Recorded(recorded) = &self.blocks[block as usize].body
                && recorded.runs.is_some()
            {
                self.earn(now);
                block = self.lose_patience(block, machine.parts().code_map);
            }
            let Compiled { body, longest, .. } = &mut self.blocks[block as usize];
            let fits = i64::from(*longest) <= i64::from(runtime.budget);
            match body {
                Body::Declined => runtime.next = Next::Interpret,
                _ if self.layout.exact && !fits => runtime.next = Next::Finish,
                Body::Recorded(recorded) => {
                    let Recorded { block, missed, .. } = &mut **recorded;
                    let values = &mut self.values;
                    direct::run(block, &self.layout, machine, &mut runtime, values, missed);
                }
                Body::Generated(entry) => {
                    let code = self.code.address(*entry);
                    let index = target_index(at, self.layout.shortest.ilog2());
                    self.targets[index] = Target::new(at, code);
                    self.enter(&mut runtime, machine, code);
                }
            }
            if runtime.next != Next::Run || runtime.budget <= 0 {
                break;
            }
        }
        let after = runtime.now();
        // Whatever is due comes before the next instruction. And if the budget
        // could not hold all the time there is, there is more.
        // Without exact deadlines, blocks run past what is due anyway.
        let over = runtime.next == Next::Interpret && runtime.budget <= 0 && self.layout.exact;
        let more = runtime.next == Next::Finish && deadline.saturating_sub(now) > MOST_TIME;
        if after > now && (over || more) {
            runtime.next = Next::Run;
        }
        Left {
            pc: runtime.pc,
            context: runtime.context,
            now: runtime.now(),
            next: runtime.next,
        }
    }

    #[cold]
    fn record<M: Machine>(
        &mut self,
        at: At,
        machine: &mut M,
        translate: &mut impl FnMut(&mut M, &Builder),
    ) -> u32 {
        let mut builder = std::mem::take(&mut self.builder);
        builder.reset(self.layout.slots, self.layout.lines, at.context);
        translate(machine, &builder);
        let mut recorded = self.keep(&mut builder);
        let block = &recorded.block;
        let variable = |at: &u32| self.changes.get(at).is_some_and(|&n| n >= OFTEN);
        let read: Vec<u32> = block.constants.iter().copied().filter(variable).collect();
        let regions = self.layout.regions.iter();
        let home = regions.zip(0..).find(|(region, _)| region.holds_code);
        if let (false, false, Some((region, i))) = (read.is_empty(), block.ops.is_empty(), home) {
            builder.reset(self.layout.slots, self.layout.lines, at.context);
            builder.read_first(&read, (i, region.value));
            translate(machine, &builder);
            if builder.block().stands_for(&recorded.block) {
                self.spare.extend(small(recorded));
                recorded = self.keep(&mut builder);
            }
        }
        self.builder = builder;
        self.add(at, recorded, machine.parts().code_map)
    }

    // What the builder has recorded, in the memory of a block that is no longer
    // needed if there is one. The builder keeps its own, which fits the largest.
    fn keep(&mut self, builder: &mut Builder) -> Box<Recorded> {
        let mut recorded = self.spare.pop().unwrap_or_default();
        recorded.block.copy(builder.block());
        recorded.runs = Some(0);
        recorded.missed.clear();
        recorded.missed.resize(recorded.block.ops.len(), false);
        recorded
    }

    // The code for `at`, if generated code could go there by itself. Unlike
    // everything else about a block, this is likely to be in the caches.
    #[inline]
    fn find(&self, at: At) -> Option<usize> {
        // Then there also has to be time for all of the block.
        if self.layout.exact {
            return None;
        }
        let target = &self.targets[target_index(at, self.layout.shortest.ilog2())];
        (target.at() == at).then_some(target.code)
    }

    // Run generated code, which is that of the block at `runtime.pc`.
    fn enter<M: Machine>(&mut self, runtime: &mut Runtime, machine: &mut M, code: usize) {
        runtime.site = Out::ELSEWHERE;
        self.stats.runs += 1;
        if self.has_floats {
            runtime.controls = crate::memory::controls();
        }
        runtime.targets = self.targets.as_ptr();
        if self.layout.burst.is_some() {
            runtime.collect(machine);
        }
        // Generated code checks no bounds, so these checks are what makes it
        // stay inside.
        let Parts {
            registers,
            regions,
            code_map: map,
        } = machine.parts();
        assert!(registers.len() >= self.layout.slots + self.layout.lines);
        runtime.registers = registers.as_mut_ptr();
        runtime.words = registers.len();
        for (i, memory) in regions.into_iter().enumerate() {
            if let Some(region) = self.layout.regions.get(i) {
                assert_eq!(memory.len(), region.size as usize);
                assert!(!region.holds_code || map.size() == memory.len());
            }
            runtime.regions[i] = memory.as_mut_ptr();
            runtime.sizes[i] = memory.len();
        }
        runtime.pages = map.pages().as_ptr();
        runtime.follows = map.size();
        runtime.bursts = self.bursts.as_mut_ptr();
        runtime.machine = std::ptr::from_mut(machine).cast();
        self.code.run(runtime, code);
        runtime.compute_as_usual([]);
        if self.layout.burst.is_some() {
            runtime.deliver(machine);
        }
        if let Some((site, next)) = runtime.site.get() {
            runtime.next = next;
            // Without any time left, that may be why it is here. Then there is
            // nothing to link, or there will be another chance.
            if next == Next::Run && runtime.budget > 0 {
                self.link(site);
            }
        }
    }

    fn add(&mut self, at: At, recorded: Box<Recorded>, map: &mut CodeMap) -> u32 {
        let block = &recorded.block;
        assert!(
            matches!(block.ops.last(), None | Some(Op::Exit(_))),
            "the block at {:#x} was recorded without an exit",
            at.pc
        );
        // Discarded and declined addresses use entries too, but no code memory.
        if self.blocks.len() >= MOST_BLOCKS {
            self.clear(map);
        }
        self.make_room(block.ops.len(), map);
        let id = self.insert(at, block, map);
        if block.ops.is_empty() {
            self.stats.declined += 1;
            self.spare.extend(small(recorded));
        } else {
            self.stats.recorded += 1;
            self.recorded.push_back(id);
            self.blocks[id as usize].body = Body::Recorded(recorded);
        }
        id
    }

    fn insert(&mut self, at: At, block: &Block, map: &mut CodeMap) -> u32 {
        let id = self.blocks.len() as u32;
        for &(start, end) in &block.sources {
            map.mark(start, end);
        }
        for &at in &block.read {
            map.watch(at);
        }
        for (start, end) in block.itself() {
            for page in CodeMap::page(start)..=CodeMap::page(end - 4) {
                let blocks = self.by_page.entry(page).or_default();
                if blocks.last() != Some(&id) {
                    blocks.push(id);
                }
            }
        }
        self.blocks.push(Compiled {
            at,
            body: Body::Declined,
            longest: block.longest(),
            sources: block.sources.clone(),
            read: block.read.clone(),
            incoming: Vec::new(),
        });
        self.by_start.insert(at, id);
        id
    }

    // Forget blocks that have waited the longest to run often enough.
    fn make_room(&mut self, operations: usize, map: &mut CodeMap) {
        self.operations += operations;
        while self.operations > MOST_OPERATIONS
            && let Some(id) = self.recorded.pop_front()
        {
            if matches!(self.blocks[id as usize].body, Body::Recorded(_)) {
                self.remove(id, map);
            }
        }
    }

    // Only when it matters, for most runs start with generated code.
    fn earn(&mut self, now: u64) {
        let cycles = u64::from(self.patience.cycles);
        match now.checked_sub(self.credited) {
            Some(elapsed) => {
                let more = elapsed / cycles;
                self.credited += more * cycles;
                self.credit = more
                    .saturating_add(self.credit.into())
                    .min(MOST_CREDIT.into()) as u32;
            }
            // Time went back, as it does when a state is loaded.
            None => self.credited = now,
        }
    }

    // Count one more run of a recorded block, or generate code for it. That can
    // give the block another number.
    fn lose_patience(&mut self, id: u32, map: &mut CodeMap) -> u32 {
        let Body::Recorded(recorded) = &mut self.blocks[id as usize].body else {
            return id;
        };
        let Recorded { block, runs, .. } = &mut **recorded;
        let Some(runs) = runs else {
            return id;
        };
        let Patience { least, most, .. } = self.patience;
        let operations = block.ops.len() as u32;
        if *runs < least || *runs < most && operations > self.credit {
            *runs += 1;
            return id;
        }
        self.credit = self.credit.saturating_sub(operations);
        let compiled = &mut self.blocks[id as usize];
        let at = compiled.at;
        let body = std::mem::replace(&mut compiled.body, Body::Declined);
        let Body::Recorded(mut recorded) = body else {
            unreachable!("just seen")
        };
        let Recorded { block, missed, .. } = &*recorded;
        self.operations -= block.ops.len();
        let first = self.sites.len() as u32;
        let mut emitted = self.code.emit(at, block, missed, &self.layout, first);
        let mut id = id;
        if matches!(emitted, Err(Refused::Full)) {
            self.clear(map);
            id = self.insert(at, block, map);
            emitted = self.code.emit(at, block, missed, &self.layout, 0);
        }
        self.blocks[id as usize].body = if let Ok(entry) = emitted {
            self.stats.blocks += 1;
            self.has_floats |= block
                .ops
                .iter()
                .any(|op| matches!(op, Op::Float(..) | Op::Dot(..) | Op::Transform(..)));
            let sites = self.code.sites().iter();
            self.sites
                .extend(sites.map(|&way| Site { way, linked: false }));
            self.spare.extend(small(recorded));
            Body::Generated(entry)
        } else {
            // It must not start to behave in another way now.
            self.operations += block.ops.len();
            self.recorded.push_back(id);
            recorded.runs = None;
            Body::Recorded(recorded)
        };
        id
    }

    fn link(&mut self, id: u32) {
        let site = &mut self.sites[id as usize];
        let Some(branch) = site.way.branch.filter(|_| !site.linked) else {
            return;
        };
        let Some(&target) = self.by_start.get(&site.way.to) else {
            return;
        };
        let block = &mut self.blocks[target as usize];
        if let Body::Generated(entry) = block.body {
            site.linked = true;
            self.code.link(branch, entry);
            block.incoming.push(id);
        }
    }

    #[cold]
    fn discard(&mut self, map: &mut CodeMap) {
        for offset in map.take_hits() {
            let page = CodeMap::page(offset);
            let Some(ids) = self.by_page.get_mut(&page) else {
                continue;
            };
            let blocks = &self.blocks;
            let hit = |id: &u32| {
                blocks[*id as usize]
                    .sources
                    .iter()
                    .any(|&(start, end)| (start..end).contains(&offset))
            };
            let dead: Vec<u32> = ids.iter().copied().filter(hit).collect();
            if !dead.is_empty() {
                *self.changes.entry(offset).or_default() += 1;
            }
            for id in dead {
                self.stats.discarded += 1;
                self.remove(id, map);
            }
        }
    }

    fn remove(&mut self, id: u32, map: &mut CodeMap) {
        let block = &mut self.blocks[id as usize];
        let (at, mut sources) = (block.at, std::mem::take(&mut block.sources));
        let read = std::mem::take(&mut block.read);
        sources.extend(read.into_iter().map(|at| (at, at + 4)));
        let body = std::mem::replace(&mut block.body, Body::Declined);
        if let Body::Recorded(recorded) = body {
            self.operations -= recorded.block.ops.len();
            self.spare.extend(small(recorded));
        }
        for site in std::mem::take(&mut block.incoming) {
            let site = &mut self.sites[site as usize];
            site.linked = false;
            if let Some(branch) = site.way.branch {
                self.code.unlink(branch);
            }
        }
        self.by_start.remove(&at);
        self.vacate(at);
        for (start, end) in sources {
            for page in CodeMap::page(start)..=CodeMap::page(end - 4) {
                let Some(ids) = self.by_page.get_mut(&page) else {
                    continue;
                };
                ids.retain(|&other| other != id);
                map.clear_page(page);
                let (first, last) = (
                    page << CodeMap::PAGE_SHIFT,
                    (page + 1) << CodeMap::PAGE_SHIFT,
                );
                for &other in ids.iter() {
                    let other = &self.blocks[other as usize];
                    for &(start, end) in &other.sources {
                        map.mark(start.max(first), end.min(last));
                    }
                    for &at in other.read.iter().filter(|&&at| CodeMap::page(at) == page) {
                        map.watch(at);
                    }
                }
            }
        }
    }
}
