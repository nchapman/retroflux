use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;

use crate::{CoreError, PathContent};

/// An ordered, multi-component load mode. The first slot is the primary image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subsystem {
    pub id: u32,
    pub ident: &'static str,
    pub description: &'static str,
    pub slots: &'static [SubsystemSlot],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubsystemSlot {
    pub description: &'static str,
    pub extensions: &'static [&'static str],
    pub need_fullpath: bool,
    pub block_extract: bool,
    pub required: bool,
    pub memory: &'static [SubsystemMemory],
}

/// A distinct persistent region of this component. IDs start at 0x100 and
/// must be unique within the subsystem, including across optional slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubsystemMemory {
    pub id: u32,
    /// 1–30 ASCII letters or digits, unique ignoring case within this slot.
    pub extension: &'static str,
}

/// Host input for one slot. Supply an explicit `Missing` for each omitted slot.
#[derive(Debug)]
pub enum SubsystemInput<'a> {
    Missing,
    Bytes(&'a [u8]),
    Path(PathBuf),
}

/// Validated emulator input. Full-path slots transfer ownership of an open file.
pub enum SubsystemContent<'a> {
    Missing,
    Bytes(&'a [u8]),
    Path(PathContent),
}

impl Subsystem {
    /// Check the complete table before advertising or loading any mode.
    pub fn validate_all(table: &[Self]) -> Result<(), CoreError> {
        // Match the Retroflux loader's limits on counted arrays.
        if table.len() > 20 {
            return Err(format!("expected at most 20 subsystems, got {}", table.len()).into());
        }
        for (index, mode) in table.iter().enumerate() {
            mode.validate(&table[..index])
                .map_err(|cause| format!("subsystem {} ({:?}): {cause}", mode.id, mode.ident))?;
        }
        Ok(())
    }

    fn validate(&self, previous: &[Self]) -> Result<(), CoreError> {
        if !valid_label(self.description) {
            return Err("description must be nonblank and NUL-free".into());
        }
        if self.ident.is_empty() || !self.ident.bytes().all(|c| c.is_ascii_lowercase()) {
            return Err("identifier must consist of lowercase ASCII letters".into());
        }
        if previous.iter().any(|mode| mode.id == self.id) {
            return Err("duplicate subsystem ID".into());
        }
        if previous.iter().any(|mode| mode.ident == self.ident) {
            return Err("duplicate subsystem identifier".into());
        }
        if !(1..=10).contains(&self.slots.len()) {
            return Err(format!("expected 1–10 slots, got {}", self.slots.len()).into());
        }
        let mut ids = HashSet::new();
        for (index, slot) in self.slots.iter().enumerate() {
            slot.validate(&mut ids)
                .map_err(|cause| format!("slot {index} ({:?}): {cause}", slot.description))?;
        }
        Ok(())
    }

    pub(crate) fn prepare<'a>(
        &self,
        inputs: &[SubsystemInput<'a>],
    ) -> Result<Vec<SubsystemContent<'a>>, CoreError> {
        if inputs.len() != self.slots.len() {
            return Err(format!("{} expects {} slots", self.ident, self.slots.len()).into());
        }
        self.slots
            .iter()
            .zip(inputs)
            .map(|(slot, input)| {
                Ok(match input {
                    SubsystemInput::Missing if !slot.required => SubsystemContent::Missing,
                    SubsystemInput::Bytes(bytes) if !slot.need_fullpath => {
                        SubsystemContent::Bytes(bytes)
                    }
                    SubsystemInput::Path(path) if slot.need_fullpath => {
                        SubsystemContent::Path(PathContent::open(path, slot.extensions)?)
                    }
                    _ => {
                        return Err(
                            format!("missing or incorrect input for {}", slot.description).into(),
                        );
                    }
                })
            })
            .collect()
    }
}

fn valid_label(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('\0')
}

impl SubsystemSlot {
    fn validate(&self, ids: &mut HashSet<u32>) -> Result<(), CoreError> {
        if !valid_label(self.description) {
            return Err("description must be nonblank and NUL-free".into());
        }
        for ext in self.extensions {
            if !valid_label(ext) || ext.contains('|') {
                return Err(format!(
                    "content extension {ext:?} must be nonblank and contain neither NUL nor '|'"
                )
                .into());
            }
        }
        if self.memory.len() > 32 {
            return Err(format!(
                "expected at most 32 memory regions, got {}",
                self.memory.len()
            )
            .into());
        }
        // RetroArch runloop.c (69a4f0ea) reserves two of 32 bytes for the dot
        // and terminator, and uses the same stem for every region in a slot.
        let mut extensions = HashSet::new();
        for &SubsystemMemory { id, extension } in self.memory {
            let cause = if id < 0x100 {
                "reserved memory ID (must be at least 0x100)"
            } else if !ids.insert(id) {
                "duplicate memory ID within subsystem"
            } else if !(1..=30).contains(&extension.len())
                || !extension.bytes().all(|c| c.is_ascii_alphanumeric())
            {
                "expected 1–30 ASCII letters or digits"
            } else if !extensions.insert(extension.to_ascii_lowercase()) {
                "duplicate extension within slot (case-insensitive)"
            } else {
                continue;
            };
            return Err(format!("memory {id}, extension {extension:?}: {cause}").into());
        }
        Ok(())
    }
}

pub(crate) struct Storage {
    pub id: u32,
    pub bytes: Box<[Cell<u8>]>,
}
