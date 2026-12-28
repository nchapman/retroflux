//! Executable memory.

#![allow(unsafe_code, reason = "maps, fills and enters executable memory")]

use crate::compiler::{Branch, Runtime, Way};
use crate::emit::{self, Assembler, Buffers, LONGEST, Ways};
use crate::host::{self, Asm};
use crate::ir::{At, Block};
use crate::miss::Misses;
use crate::{FloatMode, Layout};
use std::ops::Range;
use std::ptr::NonNull;

/// Generated code. Positions are in bytes.
pub(crate) struct Code {
    mapping: Mapping,
    // What is left of the stretch of memory in use: for the usual way through
    // blocks, and for the rest of them. Branches reach all of a stretch.
    usual: Range<usize>,
    aside: Range<usize>,
    // Whether no block is there yet.
    is_unused: bool,
    prologue: usize,
    ways: Ways,
    misses: Misses,
    buffers: Buffers,
}

// SAFETY: this owns its memory, like a `Vec`.
unsafe impl Send for Code {}

/// Why there is no code for a block.
pub(crate) enum Refused {
    /// It fits once the others are gone.
    Full,
    /// It is too large for any of our hosts.
    TooLarge,
}

impl Code {
    pub(crate) fn new(bytes: usize) -> Option<Self> {
        Self::within(Mapping::new(bytes)?)
    }

    fn within(mapping: Mapping) -> Option<Self> {
        let mut code = Self {
            mapping,
            usual: 0..0,
            aside: 0..0,
            is_unused: true,
            prologue: 0,
            ways: Ways::default(),
            misses: Misses::default(),
            buffers: Buffers::default(),
        };
        let mut asm = Asm::new(0, Vec::new());
        code.ways = emit::ways(&mut asm);
        code.start(0);
        code.append(&asm.finish(), &[])?;
        code.prologue = code.usual.start;
        code.is_unused = true;
        Some(code)
    }

    pub(crate) fn clear(&mut self) {
        self.start(0);
        self.usual.start = self.prologue;
        self.misses.clear();
    }

    /// Returns where the block starts. `missed` says which of its operations
    /// are likely to miss their region.
    pub(crate) fn emit(
        &mut self,
        at: At,
        block: &Block,
        missed: &[bool],
        layout: &Layout,
        first: u32,
    ) -> Result<u32, Refused> {
        let mut buffers = std::mem::take(&mut self.buffers);
        let done = loop {
            let before = self.misses.before();
            let places = [self.usual.start, self.aside.start].map(|at| at as u32);
            let done = emit::block(
                at,
                block,
                missed,
                layout,
                first,
                places,
                self.ways,
                &mut self.misses,
                &mut buffers,
            )
            .and_then(|()| {
                let (usual, aside) = buffers.code.split_at(buffers.usual);
                self.append(usual, aside).ok_or(Refused::Full)
            });
            if done.is_err() {
                self.misses.go_back(before);
            }
            match done {
                Err(Refused::Full) if self.is_unused => break Err(Refused::TooLarge),
                Err(Refused::Full) if self.go_on() => {}
                done => break done.map(|()| places[0]),
            }
        };
        self.buffers = buffers;
        done
    }

    /// The ways out of the last block.
    pub(crate) fn sites(&self) -> &[Way] {
        &self.buffers.sites
    }

    // Start the next stretch, if there is one.
    fn go_on(&mut self) -> bool {
        let start = self.aside.end;
        if self.mapping.bytes - start < LONGEST as usize {
            return false;
        }
        self.start(start);
        true
    }

    fn start(&mut self, start: usize) {
        let end = self.mapping.bytes.min(start + LONGEST as usize);
        let middle = start.midpoint(end) & !15;
        (self.usual, self.aside) = (start..middle, middle..end);
        self.is_unused = true;
    }

    fn append(&mut self, usual: &[u8], aside: &[u8]) -> Option<()> {
        // Some processors prefer an aligned target, and the rest don't mind.
        let sizes = [usual, aside].map(|bytes| bytes.len().next_multiple_of(16));
        if self.usual.len() < sizes[0] || self.aside.len() < sizes[1] {
            return None;
        }
        self.write(self.usual.start, usual);
        self.write(self.aside.start, aside);
        self.usual.start += sizes[0];
        self.aside.start += sizes[1];
        self.is_unused = false;
        Some(())
    }

    fn write(&mut self, at: usize, bytes: &[u8]) {
        assert!(at + bytes.len() <= self.mapping.bytes);
        // SAFETY: the range is inside our mapping. Nothing executes during
        // the write, because entering generated code borrows `self`.
        unsafe {
            let to = self.mapping.write.as_ptr().add(at);
            let run = self.mapping.run.as_ptr().add(at);
            writable(true);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
            writable(false);
            host::synchronize(to, run, bytes.len());
        }
    }

    pub(crate) fn link(&mut self, branch: Branch, target: u32) {
        if branch.over.is_none() || Asm::reaches(branch.site, target) {
            self.point(branch.site, target);
        } else {
            self.point(branch.home, target);
        }
    }

    /// Go to what handles having nowhere to go.
    pub(crate) fn unlink(&mut self, branch: Branch) {
        self.point(branch.site, branch.home);
        if let Some(over) = branch.over {
            self.point(branch.home, over);
        }
    }

    fn point(&mut self, site: u32, target: u32) {
        assert!(site as usize + 4 <= self.mapping.bytes);
        // SAFETY: inside our mapping, where any bytes are valid.
        let was = unsafe {
            let at = self.mapping.run.as_ptr().add(site as usize);
            at.cast::<[u8; 4]>().read()
        };
        let (at, bytes) = Asm::link(site, target, was);
        self.write(at as usize, &bytes);
    }

    pub(crate) fn address(&self, at: u32) -> usize {
        self.mapping.run.as_ptr() as usize + at as usize
    }

    pub(crate) fn run(&self, runtime: &mut Runtime, address: usize) {
        runtime.misses = &raw const self.misses;
        runtime.base = self.address(0);
        runtime.left = self.address(self.ways.left);
        // SAFETY: the trampoline at the start of the memory follows this
        // calling convention, and `address` is a block that `emit` generated.
        unsafe {
            let enter: host::Enter = std::mem::transmute(self.mapping.run.as_ptr());
            enter(runtime, address);
        }
    }
}

/// What the control register for floating point should hold for each mode, by
/// [`FloatMode::number`]. The first is what it holds now.
pub(crate) fn controls() -> [u32; FloatMode::COUNT] {
    let mut controls = [host::control(); FloatMode::COUNT];
    for toward_zero in [false, true] {
        for flush in [false, true] {
            let mode = FloatMode { toward_zero, flush };
            controls[mode.number() as usize] = host::control_for(mode);
        }
    }
    controls
}

/// Change that register. Compute only with what this returns, so that
/// nothing moves to before the change.
#[cold]
#[inline(always)]
pub(crate) fn set_control<const N: usize>(control: u32, values: [u32; N]) -> [u32; N] {
    // SAFETY: this comes from `controls`, so it is what was there before
    // generated code ran.
    unsafe { host::set_control(control) };
    values.map(std::hint::black_box)
}

/// Memory to write code to and to run it from. Those are the same bytes, but
/// some systems want them at two addresses.
struct Mapping {
    run: NonNull<u8>,
    write: NonNull<u8>,
    bytes: usize,
}

impl Mapping {
    fn new(bytes: usize) -> Option<Self> {
        Self::at_one_address(bytes).or_else(|| Self::at_two_addresses(bytes))
    }
}

#[cfg(unix)]
impl Mapping {
    fn at_one_address(bytes: usize) -> Option<Self> {
        #[cfg(target_os = "macos")]
        let extra = libc::MAP_JIT;
        #[cfg(not(target_os = "macos"))]
        let extra = 0;
        let access = libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC;
        let kind = libc::MAP_PRIVATE | libc::MAP_ANON | extra;
        let run = map(bytes, access, kind, -1)?;
        Some(Self {
            run,
            write: run,
            bytes,
        })
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn at_two_addresses(bytes: usize) -> Option<Self> {
        // SAFETY: makes a nameless file in memory. Old systems have no
        // function for this call, or refuse it.
        let file = unsafe {
            libc::syscall(
                libc::SYS_memfd_create,
                c"code".as_ptr(),
                libc::MFD_CLOEXEC as libc::c_uint,
            )
        } as libc::c_int;
        if file < 0 {
            return None;
        }
        let both = || {
            // SAFETY: the file is ours.
            if unsafe { libc::ftruncate(file, bytes.try_into().ok()?) } != 0 {
                return None;
            }
            let (read, shared) = (libc::PROT_READ, libc::MAP_SHARED);
            let run = map(bytes, read | libc::PROT_EXEC, shared, file)?;
            let Some(write) = map(bytes, read | libc::PROT_WRITE, shared, file) else {
                // SAFETY: just mapped, and not in use.
                unsafe { libc::munmap(run.as_ptr().cast(), bytes) };
                return None;
            };
            Some(Self { run, write, bytes })
        };
        let mapping = both();
        // SAFETY: the file is ours. The mappings keep its memory.
        unsafe { libc::close(file) };
        mapping
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn at_two_addresses(_: usize) -> Option<Self> {
        None
    }
}

#[cfg(unix)]
fn map(bytes: usize, access: i32, kind: i32, file: i32) -> Option<NonNull<u8>> {
    // SAFETY: a new mapping cannot disturb anything.
    let base = unsafe { libc::mmap(std::ptr::null_mut(), bytes, access, kind, file, 0) };
    if base == libc::MAP_FAILED {
        return None;
    }
    NonNull::new(base.cast())
}

#[cfg(unix)]
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mappings are ours, and no code in them is running.
        unsafe {
            libc::munmap(self.run.as_ptr().cast(), self.bytes);
            if self.write != self.run {
                libc::munmap(self.write.as_ptr().cast(), self.bytes);
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(super) fn VirtualAlloc(at: *mut u8, bytes: usize, kind: u32, access: u32) -> *mut u8;
        pub(super) fn VirtualFree(at: *mut u8, bytes: usize, kind: u32) -> i32;
        pub(super) fn GetCurrentProcess() -> *mut u8;
        pub(super) fn FlushInstructionCache(process: *mut u8, at: *const u8, bytes: usize) -> i32;
    }
    pub(super) const COMMIT_AND_RESERVE: u32 = 0x3000;
    pub(super) const RELEASE: u32 = 0x8000;
    pub(super) const EXECUTE_READ_WRITE: u32 = 0x40;
}

/// Tells the system that code changed.
///
/// # Safety
/// The range must be mapped.
#[cfg(windows)]
pub(crate) unsafe fn flush(at: *const u8, bytes: usize) {
    // SAFETY: see above. The handle needs no closing.
    unsafe { windows::FlushInstructionCache(windows::GetCurrentProcess(), at, bytes) };
}

#[cfg(windows)]
impl Mapping {
    fn at_one_address(bytes: usize) -> Option<Self> {
        use windows::{COMMIT_AND_RESERVE, EXECUTE_READ_WRITE, VirtualAlloc};
        // SAFETY: a new allocation cannot disturb anything.
        let run = NonNull::new(unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                bytes,
                COMMIT_AND_RESERVE,
                EXECUTE_READ_WRITE,
            )
        })?;
        Some(Self {
            run,
            write: run,
            bytes,
        })
    }

    fn at_two_addresses(_: usize) -> Option<Self> {
        None
    }
}

#[cfg(windows)]
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the allocation is ours, and no code in it is running.
        unsafe { windows::VirtualFree(self.run.as_ptr(), 0, windows::RELEASE) };
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe fn writable(on: bool) {
    // SAFETY: affects only this thread's view of our MAP_JIT memory.
    unsafe { libc::pthread_jit_write_protect_np(i32::from(!on)) };
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
unsafe fn writable(_: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_that_refuses_memory_gets_no_code() {
        assert!(Code::new(0).is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn code_runs_from_another_address_than_it_was_written_to() {
        let mapping = Mapping::at_two_addresses(1 << 16).expect("since Linux 3.17");
        assert_ne!(mapping.run, mapping.write);
        crate::tests::exercise(Code::within(mapping).expect("enough for the start"));
    }
}
