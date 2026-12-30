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
//! Fixed opcodes can also use Rust integers, e.g. `Halt(0x76)`. Write widths,
//! group sizes, opcodes, encoding strings and profile names without suffixes.
//! Omit the final `_` arm to require complete coverage at compile time.
//! Otherwise it handles unclaimed words. Overlaps are errors, not priority rules.
//! Use ordinary Rust inside an arm for exceptions within a family. The optional
//! `identify = name` emits a function of the same visibility taking just the
//! word and returning `Option<&'static str>` without executing guest code.
//! A named row identifies even if its handler rejects the word. Only a
//! word handled by the explicit `_` fallback returns `None`.
//! Row names in identification and profile labels omit Rust's raw identifier
//! prefix: for example, `r#move` identifies as `"move"`.
//! Check every byte against an independent list of defined or reserved
//! opcodes with [`assert_byte_map!`]. For exhaustive ALU tests [`byte_cases`]
//! pairs every possible byte operand with each initial flag state.
//!
//! For a hot direct byte decoder, `#[decoder(8, specialize)]` emits one
//! literal match arm per covered byte, with constant field inputs. This can
//! remove secondary dispatch on register and operation selectors. It also
//! duplicates the arm bodies (including any local statics), so put shared
//! state outside the match and measure code size and runtime before opting
//! in. Use a `byte:b8` field for a constant copy of the entire opcode;
//! the original binding keeps its Rust semantics. Missing bytes still
//! execute the single fallback. This option combines
//! with `identify`, but not with wider words.
//!
//! For complete maps with a common fixed prefix **width**, try
//! `#[decoder(16, group = 3)]` to dispatch on the top three bits first.
//! Each row must specify those bits literally. This changes only the
//! shape of the match; operands still come from the full fetched word.
//! Measure the result on real workloads. Do not combine with `specialize`
//! or a fallback arm.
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
//! To measure selections use `profile(cfg_predicate, "group", NAMES, callback)`.
//! The predicate is evaluated in the guest, e.g. `feature = "profile"`.
//! When enabled, the decoder emits a crate-visible array of Lab counter
//! names and calls `callback(index: usize)` once before the selected handler.
//!
//! ```
//! use retroflux_cpu::decoder;
//! #[decoder(8, profile(all(), "cpu.example", ROWS, hit))]
//! fn execute(op: u8, mut hit: impl FnMut(usize)) -> bool {
//!     match op {
//!         Halt(0x76) => true,
//!         _ => false,
//!     }
//! }
//! let mut counts = [0u64; ROWS.len()];
//! execute(0x76, |row| counts[row] += 1);
//! assert_eq!(ROWS, ["dist.cpu.example.Halt", "dist.cpu.example._"]);
//! assert_eq!(counts, [1, 0]);
//! ```
//!
//! Indices follow source order, **not** opcode order. Use names across
//! builds. The explicit fallback is `_`; an implicit unreachable arm has
//! no entry. Specialization preserves one bucket per original row.
//! Neither `identify` nor a disabled probe calls the hook. For a const
//! decoder that builds a table, count at runtime in the guest instead.
//!
//! A missing row reports the **first uncovered word** as well as the
//! number missing, even on a 32-bit map. Fields cannot reuse the opcode,
//! another field in the row, a parameter or a preceding `let` binding.
//! This check includes destructuring but cannot see inside other macros.
//!
//! Each map is checked independently. If the caller already handled a
//! prefix, name it explicitly rather than widening an adjacent row:
//!
//! ```
//! use retroflux_cpu::decoder;
//! #[decoder(8, group = 1)]
//! fn sequential(word: u8) -> u8 {
//!     match word {
//!         Immediate("0 value:b7") => value,
//!         Register("10 reg:b6") => reg,
//!         AlreadyIssued("11 ......") => unreachable!("branch handled before fetch"),
//!     }
//! }
//! assert_eq!(sequential(0x81), 1);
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
