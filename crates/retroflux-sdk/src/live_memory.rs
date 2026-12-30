use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use crate::{CoreError, Emulator, NativeSession, SessionId};

/// Fixed, single-threaded storage. Cloning shares the allocation, not the bytes.
/// Keep this allocation as the machine's actual memory through reset and restore.
#[derive(Clone)]
pub struct LiveMemory(Rc<[Cell<u8>]>);

impl fmt::Debug for LiveMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveMemory")
            .field("len", &self.cells().len())
            .finish_non_exhaustive()
    }
}

impl LiveMemory {
    pub fn new(len: usize) -> Self {
        Self((0..len).map(|_| Cell::new(0)).collect())
    }

    /// Capture independent bytes for serialization or inspection.
    pub fn snapshot(&self) -> Vec<u8> {
        self.cells().iter().map(Cell::get).collect()
    }

    /// Copy the current contents into independent storage for staging changes.
    /// Unlike `clone`, writes to this copy cannot affect retained views.
    #[must_use]
    pub fn detached_copy(&self) -> Self {
        Self(self.cells().iter().cloned().collect())
    }

    /// Update every shared view in place. A length mismatch changes no bytes.
    pub fn copy_from_slice(&self, bytes: &[u8]) -> Result<(), CoreError> {
        let expected = self.cells().len();
        if bytes.len() != expected {
            return Err(
                format!("live memory expects {expected} bytes, got {}", bytes.len()).into(),
            );
        }
        for (cell, &byte) in self.cells().iter().zip(bytes) {
            cell.set(byte);
        }
        Ok(())
    }

    pub fn cells(&self) -> &[Cell<u8>] {
        &self.0
    }
}

/// The loaded machine's stable memory. Live system/video buffers take precedence
/// over observation snapshots in [`MemoryView`] and the exporter. Descriptors are in priority order.
#[derive(Debug, Default)]
pub struct MemoryLayout {
    pub system: Option<LiveMemory>,
    pub video: Option<LiveMemory>,
    pub descriptors: Vec<MemoryDescriptor>,
    /// None leaves policy to the host. Some(true) requires accessible live memory.
    /// Without a map, any exposed system and video RAM must be live, not snapshots.
    pub achievements: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub enum MemorySource {
    #[default]
    Unmapped,
    Live(LiveMemory),
    SaveRam,
    Rtc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemoryWidth {
    #[default]
    Byte,
    Two,
    Four,
    Eight,
}

/// Properties of the emulated memory, not host pointer alignment guarantees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryFlags {
    pub constant: bool,
    pub big_endian: bool,
    pub system_ram: bool,
    pub save_ram: bool,
    pub video_ram: bool,
    pub alignment: MemoryWidth,
    pub minimum_size: MemoryWidth,
}

/// A linear range (select = 0) or a chip selected by address bits.
/// Offset and length count bytes in the backing allocation, not guest addresses.
#[derive(Clone, Debug, Default)]
pub struct MemoryDescriptor {
    pub source: MemorySource,
    pub flags: MemoryFlags,
    pub space: &'static str,
    /// Byte offset from the shared allocation base. RetroArch's cheat manager
    /// ignores this field for system RAM; prefer zero for cheat search buffers.
    pub offset: usize,
    pub start: usize,
    /// Bits required to match start. Zero requires a naturally aligned power-of-two range.
    pub select: usize,
    /// Address pins removed before indexing the chip, allowing mirrors.
    pub disconnect: usize,
    /// Zero infers the span from the map's address width, select and disconnect.
    pub len: usize,
}

fn low_bits(max: usize) -> usize {
    usize::MAX.checked_shr(max.leading_zeros()).unwrap_or(0)
}

// Remove pins from high to low so the remaining bit positions stay valid.
fn connected(mut address: usize, mut disconnect: usize) -> usize {
    while disconnect != 0 {
        let pin = disconnect.isolate_highest_one();
        let below = pin - 1;
        address = (address & below) | ((address >> 1) & !below);
        disconnect ^= pin;
    }
    address
}

impl MemoryDescriptor {
    fn last_address(&self) -> Result<usize, CoreError> {
        if self.select != 0 {
            if self.start & !self.select != 0 {
                return Err("memory start has bits outside select".into());
            }
            return Ok(self.select);
        }
        if !self.len.is_power_of_two()
            || !self.start.is_multiple_of(self.len)
            || self.disconnect != 0
        {
            return Err(
                "linear memory needs an aligned power-of-two span and no disconnect".into(),
            );
        }
        Ok(self.start | (self.len - 1))
    }

    fn index(&self, address: usize) -> Option<usize> {
        let mut index = address.checked_sub(self.start)?;
        if self.select == 0 {
            if index >= self.len {
                return None;
            }
        } else {
            if address & self.select != self.start {
                return None;
            }
            index = connected(index, self.disconnect);
            // libretro.h: discard high address bits until the byte fits.
            while index >= self.len {
                index ^= index.isolate_highest_one();
            }
        }
        self.offset.checked_add(index)
    }
}

impl MemoryLayout {
    // RetroArch 69a4f0e runloop.c infers a common bus width across descriptors.
    fn address_mask(&self) -> Result<usize, CoreError> {
        let mut max = 1;
        for d in &self.descriptors {
            max = max.max(d.last_address()?);
        }
        Ok(low_bits(max))
    }

    pub(crate) fn validate(
        &mut self,
        emulator: &impl Emulator,
        save: usize,
        rtc: usize,
    ) -> Result<usize, CoreError> {
        for view in [&self.system, &self.video].into_iter().flatten() {
            if view.cells().is_empty() {
                return Err("empty live RAM view".into());
            }
        }
        u32::try_from(self.descriptors.len())?;
        let mask = self.address_mask()?;
        let mut names = std::collections::HashSet::new();
        let mut accessible = self.system.is_some() || self.video.is_some() || save != 0;
        for d in &mut self.descriptors {
            if d.space.len() > 8
                || !d
                    .space
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err("invalid memory address space name".into());
            }
            names.insert(d.space);
            if d.len == 0 {
                d.len = low_bits(connected(mask & !d.select, d.disconnect))
                    .checked_add(1)
                    .ok_or("memory span overflow")?;
            }
            let capacity = match &d.source {
                MemorySource::Live(memory) => memory.cells().len(),
                MemorySource::SaveRam => save,
                MemorySource::Rtc => rtc,
                MemorySource::Unmapped => {
                    if d.flags != MemoryFlags::default() || d.offset != 0 {
                        return Err("unmapped memory cannot have flags or offset".into());
                    }
                    continue;
                }
            };
            if d.offset.checked_add(d.len).is_none_or(|end| end > capacity) {
                return Err("memory descriptor exceeds its backing storage".into());
            }
            accessible = true;
        }
        for name in &names {
            if let Some(prefix) = name.strip_suffix(|c| matches!(c, '0'..='9' | 'A'..='F'))
                && names.contains(prefix)
            {
                return Err("ambiguous memory address space names".into());
            }
        }
        if self.achievements == Some(true) {
            // Without a map, rcheevos retains standard RAM pointers, not snapshots.
            if self.descriptors.is_empty() {
                if self.system.is_none() && !emulator.system_ram().is_empty() {
                    return Err(
                        "achievements cannot use legacy system RAM; supply MemoryLayout::system"
                            .into(),
                    );
                }
                if self.video.is_none() && !emulator.video_ram().is_empty() {
                    return Err(
                        "achievements cannot use legacy video RAM; supply MemoryLayout::video"
                            .into(),
                    );
                }
            }
            if !accessible {
                return Err("achievement support requires live memory".into());
            }
        }
        Ok(mask)
    }
}

/// A validated map for one load. Retain this between steps, not a borrow of the session.
#[derive(Debug)]
pub struct MemoryMap {
    owner: SessionId,
    layout: MemoryLayout,
    mask: usize,
}

impl MemoryMap {
    pub(crate) fn new(owner: SessionId, layout: MemoryLayout, mask: usize) -> Self {
        Self {
            owner,
            layout,
            mask,
        }
    }

    /// Normalized declarations, including inferred lengths.
    pub fn layout(&self) -> &MemoryLayout {
        &self.layout
    }

    /// Borrow the loaded machine for a batch of reads. Never combine live
    /// handles from one load with another machine's persistent storage.
    pub fn view<'a, E: Emulator>(
        &'a self,
        session: &'a NativeSession<E>,
    ) -> Result<MemoryView<'a, E>, CoreError> {
        if self.owner != session.graphics_id() {
            return Err("memory map belongs to a different session".into());
        }
        session.require_readable()?;
        Ok(MemoryView { map: self, session })
    }

    /// Return the first matching descriptor and the byte index in its allocation
    /// (including offset). An explicit hole blocks lower-priority matches.
    pub fn resolve(&self, space: &str, address: usize) -> Option<(&MemoryDescriptor, usize)> {
        if address > self.mask {
            return None;
        }
        for d in &self.layout.descriptors {
            if d.space == space
                && let Some(index) = d.index(address)
            {
                return (!matches!(d.source, MemorySource::Unmapped)).then_some((d, index));
            }
        }
        None
    }
}

/// A short-lived observation of the machine that supplied the map.
pub struct MemoryView<'a, E> {
    map: &'a MemoryMap,
    session: &'a NativeSession<E>,
}

impl<'a, E: Emulator> MemoryView<'a, E> {
    fn source(&self, source: &'a MemorySource) -> Option<&'a [Cell<u8>]> {
        match source {
            MemorySource::Live(memory) => Some(memory.cells()),
            MemorySource::SaveRam => Some(self.session.battery()),
            MemorySource::Rtc => Some(self.session.rtc()),
            MemorySource::Unmapped => None,
        }
    }

    /// Full backing storage for the descriptor at this index, before its offset.
    pub fn backing(&self, descriptor: usize) -> Option<&'a [Cell<u8>]> {
        self.source(&self.map.layout.descriptors.get(descriptor)?.source)
    }

    /// Read a mapped byte without invoking the machine.
    pub fn read(&self, space: &str, address: usize) -> Option<u8> {
        let (d, index) = self.map.resolve(space, address)?;
        Some(self.source(&d.source)?.get(index)?.get())
    }

    /// Prefer live storage. An empty legacy slice means unsupported.
    pub fn system_ram(&self) -> RamView<'a> {
        match &self.map.layout.system {
            Some(memory) => RamView::Live(memory.cells()),
            None => RamView::Borrowed(self.session.system_ram()),
        }
    }

    /// As for [`Self::system_ram`], but for video RAM.
    pub fn video_ram(&self) -> RamView<'a> {
        match &self.map.layout.video {
            Some(memory) => RamView::Live(memory.cells()),
            None => RamView::Borrowed(self.session.video_ram()),
        }
    }
}

/// A read boundary, not an immutable alias into writable live storage.
#[derive(Clone, Copy)]
pub enum RamView<'a> {
    Live(&'a [Cell<u8>]),
    Borrowed(&'a [u8]),
}

impl<'a> RamView<'a> {
    pub fn len(self) -> usize {
        match self {
            Self::Live(cells) => cells.len(),
            Self::Borrowed(bytes) => bytes.len(),
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Read now, copying only when the backing bytes can change through aliases.
    pub fn bytes(self) -> Cow<'a, [u8]> {
        match self {
            Self::Live(cells) => Cow::Owned(cells.iter().map(Cell::get).collect()),
            Self::Borrowed(bytes) => Cow::Borrowed(bytes),
        }
    }
}
