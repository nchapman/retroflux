//! Checked instruction encodings around ordinary Rust handlers.
//!
//! Use [`Word`] for arithmetic that should work on integers and, optionally,
//! symbolic operands (feature `record`). Decoding and arithmetic are independent:
//! a direct-only handler can still use plain Rust throughout.
//!
//! Start with a function or method ending in a `match` on a fetched word.
//! Give each arm a name and an encoding, **most significant bit first**.
//! The macro binds operands in that arm only. The guest still decides when to
//! fetch, read registers, advance time, or take a fault.
//!
//! ```
//! use retroflux_cpu::decoder;
//!
//! struct Machine([u8; 8]);
//!
//! impl Machine {
//!     #[decoder(8, identify = mnemonic)]
//!     fn execute(&mut self, opcode: u8) -> Result<(), u8> {
//!         match opcode {
//!             Copy("00 dst:r3 src:r3") => {
//!                 self.0[dst] = self.0[src];
//!                 Ok(())
//!             }
//!             Clear("01000 dst:r3") => {
//!                 self.0[dst] = 0;
//!                 Ok(())
//!             }
//!             _ => Err(opcode),
//!         }
//!     }
//! }
//!
//! let mut machine = Machine([7; 8]);
//! assert_eq!(Machine::mnemonic(0x41), Some("Clear"));
//! machine.execute(0x41).unwrap();
//! machine.execute(0x11).unwrap();
//! assert_eq!(machine.0[2], 0);
//! assert_eq!(machine.execute(0xff), Err(0xff));
//! ```
//!
//! Use `8`, `16` or `32` with a `u8`, `u16` or `u32` local respectively.
//! `0` and `1` fix bits, `.` ignores one bit. Separate fields with spaces:
//!
//! | Field | Binding |
//! | --- | --- |
//! | `dst:r3` | Three-bit index as `usize` |
//! | `src:b3` | Three-bit selector as `u8` (1–8 bits) |
//! | `load:bool` | One bit as `bool` (set means `true`) |
//! | `amount:u5` | Five-bit unsigned value as `u32` |
//! | `offset:s12` | Twelve-bit value sign-extended to the `u32` bit pattern |
//!
//! Fixed opcodes can also use unsuffixed Rust integers, e.g. `Halt(0x76)`.
//! Omit the final `_` arm to require complete coverage at compile time.
//! Otherwise it handles unclaimed words. Overlaps are errors, not priority rules.
//! Use ordinary Rust inside an arm for exceptions within a family. The optional
//! `identify = name` emits a function of the same visibility taking just the
//! word and returning `Option<&'static str>` without executing guest code.
//! Check every byte against an independent list of defined or reserved
//! opcodes with [`assert_byte_map!`]. For exhaustive ALU tests [`byte_cases`]
//! pairs every possible byte operand with each initial flag state.
//!
//! For a hot direct byte decoder, `#[decoder(8, specialize)]` emits one
//! literal match arm per covered byte, with constant field inputs. This can
//! remove secondary dispatch on register and operation selectors. It also
//! duplicates the arm bodies (including any local statics), so put shared
//! state outside the match and measure code size and runtime before opting
//! in. Missing bytes still execute the single fallback. This option combines
//! with `identify`, not with `plan` or wider words.
//!
//! For complete maps with a common fixed prefix **width**, try
//! `#[decoder(16, group = 3)]` to dispatch on the top three bits first.
//! Each row must specify those bits literally. This changes only the
//! shape of the match; operands still come from the full fetched word.
//! Measure the result on real workloads. Do not combine with `specialize`,
//! `plan` or a fallback arm.
//!
//! ```compile_fail
//! #[retroflux_cpu::decoder(16, group = 2)]
//! fn too_broad(word: u16) {
//!     match word {
//!         Low("0 ...............") => (),
//!         High("1 ...............") => (),
//!     }
//! }
//! ```
//!
//! For an optional split between classification and execution, use `plan`
//! on a **free function** and match a plan instead of a raw word. The macro
//! generates the named type with the function's visibility. `decode` only
//! selects a row (including fallback); the handler still extracts fields
//! and reads live state each time. Plans are local to this build, not a
//! serialized format. Only construct them with `decode`. On reuse, compare
//! the entire timed fetch with `word()` **before** changing machine state.
//!
//! ```
//! #[retroflux_cpu::decoder(8, plan = Plan)]
//! fn execute(plan: Plan, reg: u8) -> u8 {
//!     match plan {
//!         Add("0000 n:b4") => reg.wrapping_add(n),
//!         _ => reg,
//!     }
//! }
//! let plan = Plan::decode(3);
//! assert_eq!(execute(plan, 7), 10);
//! assert_eq!(execute(plan, 255), 2);
//! ```
//!
//! ```compile_fail
//! #[retroflux_cpu::decoder(8)]
//! fn ambiguous(word: u8) {
//!     match word {
//!         Move("01 ......") => (),
//!         Halt("01110110") => (), // also matched by Move
//!         _ => (),
//!     }
//! }
//! ```

#![no_std]

#[cfg(feature = "record")]
extern crate alloc;

mod check;
#[cfg(feature = "record")]
pub mod record;
mod word;

pub use check::{byte_cases, operand_cases};
pub use retroflux_cpu_macros::decoder;
pub use word::{Difference, Sum, Word};

/// Add an index without carrying out of the low byte of a 16-bit address.
/// The guest decides whether to wrap, perform a dummy read or charge a cycle.
///
/// ```
/// use retroflux_cpu::add_in_page;
/// assert_eq!(add_in_page(0x12ff, 1), 0x1200);
/// assert_eq!(add_in_page(0xffff, 0xff), 0xfffe);
/// assert_eq!(add_in_page(0x1200, 0xff), 0x12ff);
/// ```
#[inline]
pub const fn add_in_page(base: u16, index: u8) -> u16 {
    (base & 0xff00) | (base as u8).wrapping_add(index) as u16
}
