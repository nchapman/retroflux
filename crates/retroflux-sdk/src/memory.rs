use crate::Location;

/// A physical byte range. Names are unique within a machine; offsets start at zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion {
    pub name: &'static str,
    pub len: u64,
}

impl MemoryRegion {
    /// Construct a location only for offsets inside this region.
    pub fn location(self, offset: u64) -> Option<Location> {
        (offset < self.len).then_some(Location {
            region: self.name,
            offset,
        })
    }
}

/// A byte address in a machine-defined space, such as `cpu`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogicalAddress<'a> {
    pub space: &'a str,
    pub address: u64,
}

/// Optional native inspection, independent of [`crate::Emulator`]. No query
/// may advance time, trigger bus side effects or otherwise change machine state.
/// Return `None` rather than guessing an unknown mapping or fabricating a byte.
pub trait InspectMemory {
    /// Physical storage in a stable layout for this load, without mirrors.
    fn regions(&self) -> &[MemoryRegion];

    /// Resolve the current mapping to an in-bounds physical byte. Mirrors
    /// resolve identically. Re-resolve after execution or a state change.
    fn resolve(&self, address: LogicalAddress<'_>) -> Option<Location>;

    /// Read a physical byte regardless of the active bank. Unknown regions,
    /// out-of-bounds offsets and unavailable bytes return `None`.
    fn peek(&self, location: Location) -> Option<u8>;

    /// Inspect the mapped storage, not the result of a simulated bus access.
    fn peek_logical(&self, address: LogicalAddress<'_>) -> Option<u8> {
        self.peek(self.resolve(address)?)
    }
}
