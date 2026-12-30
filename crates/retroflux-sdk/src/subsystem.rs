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
        fn label(text: &str) -> bool {
            !text.trim().is_empty() && !text.contains('\0')
        }
        // Match the Retroflux loader's limits on counted arrays.
        if table.len() > 20 {
            return Err("too many subsystems".into());
        }
        for (index, mode) in table.iter().enumerate() {
            if !label(mode.description)
                || mode.ident.is_empty()
                || !mode.ident.bytes().all(|c| c.is_ascii_lowercase())
                || table[..index]
                    .iter()
                    .any(|m| m.id == mode.id || m.ident == mode.ident)
                || !(1..=10).contains(&mode.slots.len())
            {
                return Err(format!("invalid or duplicate subsystem {:?}", mode.ident).into());
            }
            let mut ids = HashSet::new();
            for slot in mode.slots {
                if !label(slot.description)
                    || slot.extensions.iter().any(|e| !label(e) || e.contains('|'))
                    || slot.memory.len() > 32
                {
                    return Err(format!("invalid slot in subsystem {}", mode.ident).into());
                }
                // RetroArch runloop.c (69a4f0ea) reserves two of 32 bytes for
                // the dot and terminator, and uses the same stem for every region.
                let mut extensions = HashSet::new();
                for region in slot.memory {
                    if region.id < 0x100
                        || !ids.insert(region.id)
                        || !(1..=30).contains(&region.extension.len())
                        || !region.extension.bytes().all(|c| c.is_ascii_alphanumeric())
                        || !extensions.insert(region.extension.to_ascii_lowercase())
                    {
                        return Err(format!("invalid subsystem memory {}", region.id).into());
                    }
                }
            }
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

pub(crate) struct Storage {
    pub id: u32,
    pub bytes: Box<[Cell<u8>]>,
}
