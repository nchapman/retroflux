//! What to do when an access misses its region, for one routine to look up.
//!
//! Most accesses never miss, so generated code only has a number for each.

use crate::{At, Width};

/// Where generated code left a value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Kept {
    Known(u32),
    /// Index of a word on the stack.
    Word(u32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    /// Where the result goes, if anywhere.
    Load {
        to: Option<u32>,
        signed: bool,
        width: Width,
    },
    Store {
        value: Kept,
    },
}

/// Have the core interpret the instruction instead.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Again {
    pub at: At,
    pub cost: u32,
    /// Whether to do so for every load.
    pub loads: bool,
    /// Bits that the address must not have.
    pub low: u32,
    // Registers to write back, in the list for all misses.
    writes: (u32, u32),
    // The words that the block came from, in another.
    sources: (u32, u32),
}

/// One access.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Miss {
    /// Where to go on, in bytes from the start of the code memory.
    pub back: u32,
    /// See [`crate::compiler::describe`].
    pub about: u32,
    pub address: Kept,
    pub kind: Kind,
    pub again: Option<Again>,
}

/// Every access that can miss, by number.
#[derive(Default)]
pub(crate) struct Misses {
    list: Vec<Miss>,
    writes: Vec<(u8, Kept)>,
    sources: Vec<(u32, u32)>,
}

/// How many there were.
#[derive(Clone, Copy)]
pub(crate) struct Before {
    list: usize,
    writes: usize,
    sources: usize,
}

impl Misses {
    pub(crate) fn before(&self) -> Before {
        Before {
            list: self.list.len(),
            writes: self.writes.len(),
            sources: self.sources.len(),
        }
    }

    /// Forget those of a block that did not fit.
    pub(crate) fn go_back(&mut self, before: Before) {
        self.list.truncate(before.list);
        self.writes.truncate(before.writes);
        self.sources.truncate(before.sources);
    }

    pub(crate) fn clear(&mut self) {
        self.list.clear();
        self.writes.clear();
        self.sources.clear();
    }

    /// Returns its number.
    pub(crate) fn push(&mut self, miss: Miss) -> u32 {
        self.list.push(miss);
        self.list.len() as u32 - 1
    }

    /// Where a block starts to name its sources.
    pub(crate) fn add_sources(&mut self, sources: &[(u32, u32)]) -> (u32, u32) {
        let start = self.sources.len() as u32;
        self.sources.extend_from_slice(sources);
        (start, self.sources.len() as u32)
    }

    pub(crate) fn again(
        &mut self,
        (at, cost): (At, u32),
        loads: bool,
        low: u32,
        writes: impl Iterator<Item = (u8, Kept)>,
        sources: (u32, u32),
    ) -> Again {
        let start = self.writes.len() as u32;
        self.writes.extend(writes);
        Again {
            at,
            cost,
            loads,
            low,
            writes: (start, self.writes.len() as u32),
            sources,
        }
    }

    pub(crate) fn get(&self, number: u32) -> &Miss {
        &self.list[number as usize]
    }

    pub(crate) fn get_mut(&mut self, number: u32) -> &mut Miss {
        &mut self.list[number as usize]
    }

    pub(crate) fn writes(&self, again: &Again) -> &[(u8, Kept)] {
        &self.writes[again.writes.0 as usize..again.writes.1 as usize]
    }

    /// Whether `changed`, from [`crate::CodeMap::changed`], is in the block.
    pub(crate) fn in_block(&self, again: &Again, changed: u32) -> bool {
        self.sources[again.sources.0 as usize..again.sources.1 as usize]
            .iter()
            .any(|&(start, end)| (start + 1..=end).contains(&changed))
    }
}
