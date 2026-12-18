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

/// A logical window onto one caller-selected bank of a physical region.
/// The machine chooses the device and bank; the window never wraps a bank
/// number or performs a bus access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankWindow<'a> {
    start: LogicalAddress<'a>,
    len: u64,
    bank_len: u64,
}

impl<'a> BankWindow<'a> {
    /// Map one bank without mirrors. Lengths are in bytes.
    pub const fn new(start: LogicalAddress<'a>, bank_len: u64) -> Self {
        Self {
            start,
            len: bank_len,
            bank_len,
        }
    }

    /// Repeat the selected bank across `len` logical bytes. The last repeat
    /// may be partial. Zero lengths or a range past `u64::MAX` map nothing.
    pub const fn mirrored(start: LogicalAddress<'a>, len: u64, bank_len: u64) -> Self {
        Self {
            start,
            len,
            bank_len,
        }
    }

    /// Test logical containment independently of the selected physical bank.
    pub fn contains(self, address: LogicalAddress<'_>) -> bool {
        self.bank_len != 0
            && address.space == self.start.space
            && self.len != 0
            && self
                .start
                .address
                .checked_add(self.len - 1)
                .is_some_and(|last| (self.start.address..=last).contains(&address.address))
    }

    /// Resolve one byte in a region of consecutive banks numbered from zero.
    /// Overflow and bytes beyond the physical region return `None`.
    pub fn resolve(
        self,
        address: LogicalAddress<'_>,
        region: MemoryRegion,
        bank: u64,
    ) -> Option<Location> {
        if !self.contains(address) {
            return None;
        }
        let within = (address.address - self.start.address) % self.bank_len;
        region.location(bank.checked_mul(self.bank_len)?.checked_add(within)?)
    }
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
