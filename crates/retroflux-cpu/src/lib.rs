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
//! | `amount:u5` | Five-bit unsigned value as `u32` |
//! | `offset:s12` | Twelve-bit value sign-extended to the `u32` bit pattern |
//!
//! The final `_` arm is mandatory. Overlaps are errors, not priority rules.
//! Use ordinary Rust inside an arm for exceptions within a family. The optional
//! `identify = name` emits a function of the same visibility taking just the
//! word and returning `Option<&'static str>` without executing guest code.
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

#[cfg(feature = "record")]
pub mod record;
mod word;

pub use retroflux_cpu_macros::decoder;
pub use word::Word;
