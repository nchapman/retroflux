//! Optional development-only CPU and register observations. No SDK, C ABI or
//! runtime hooks are required. See docs/traces.md for the capture contract.

pub use retroflux_recording as recording;
pub mod execution;
pub mod investigate;
pub mod registers;
pub mod sm83;
pub mod timeline;
pub mod watch;
