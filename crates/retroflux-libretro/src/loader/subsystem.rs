//! Descriptors are borrowed only for the duration of SET_SUBSYSTEM_INFO.
use std::path::Path;

use retroflux_libretro_sys::{RETRO_MEMORY_RTC, RETRO_MEMORY_SAVE_RAM, retro_subsystem_info};

use super::copy_text;
use crate::content::{Content, ContentOverrides};
use crate::{CoreError, SystemInfo};

const MAX_SUBSYSTEMS: usize = 20;
const MAX_ROMS: u32 = 10;
const MAX_REGIONS: u32 = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subsystem {
    pub description: String,
    pub ident: String,
    pub id: u32,
    pub roms: Vec<SubsystemRom>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubsystemRom {
    pub description: String,
    pub extensions: Vec<String>,
    pub need_fullpath: bool,
    pub block_extract: bool,
    pub required: bool,
    pub memory: Vec<SubsystemMemory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubsystemMemory {
    pub extension: String,
    pub id: u32,
}

/// # Safety
/// The core lends a terminated table with readable counted arrays and C strings.
pub(super) unsafe fn copy(entries: *const retro_subsystem_info) -> Option<Vec<Subsystem>> {
    if entries.is_null() {
        return None;
    }
    let mut result: Vec<Subsystem> = Vec::new();
    // Never truncate a table: a partial registration changes the load ABI.
    // SAFETY: All reads are within the supplied arrays, through the terminator.
    unsafe {
        for i in 0..=MAX_SUBSYSTEMS {
            let entry = &*entries.add(i);
            if entry.ident.is_null() {
                return (entry.desc.is_null()
                    && entry.roms.is_null()
                    && entry.num_roms == 0
                    && entry.id == 0)
                    .then_some(result);
            }
            let ident = copy_text(entry.ident, "ident").ok()?;
            if i == MAX_SUBSYSTEMS
                || ident.is_empty()
                || !ident.bytes().all(|c| c.is_ascii_lowercase())
                || result.iter().any(|s| s.ident == ident || s.id == entry.id)
                || !(1..=MAX_ROMS).contains(&entry.num_roms)
                || entry.roms.is_null()
            {
                return None;
            }
            let mut roms = Vec::new();
            for j in 0..entry.num_roms {
                let rom = &*entry.roms.add(j as usize);
                if rom.num_memory > MAX_REGIONS || (rom.num_memory != 0 && rom.memory.is_null()) {
                    return None;
                }
                let mut memory = Vec::new();
                for k in 0..rom.num_memory {
                    let mem = &*rom.memory.add(k as usize);
                    // libretro.h:5701–5718 reserves the low IDs. Never treat
                    // system/video RAM as a writable persistence buffer.
                    if !matches!(
                        mem.type_,
                        RETRO_MEMORY_SAVE_RAM | RETRO_MEMORY_RTC | 0x100..
                    ) {
                        return None;
                    }
                    let extension = copy_text(mem.extension, "extension").ok()?;
                    if extension.is_empty()
                        || extension.len() > 32
                        || !extension.bytes().all(|c| c.is_ascii_alphanumeric())
                    {
                        return None;
                    }
                    memory.push(SubsystemMemory {
                        extension,
                        id: mem.type_,
                    });
                }
                let extensions = if rom.valid_extensions.is_null() {
                    Vec::new()
                } else {
                    copy_text(rom.valid_extensions, "valid_extensions")
                        .ok()?
                        .split('|')
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                };
                roms.push(SubsystemRom {
                    description: copy_text(rom.desc, "rom description").ok()?,
                    extensions,
                    need_fullpath: rom.need_fullpath,
                    block_extract: rom.block_extract,
                    required: rom.required,
                    memory,
                });
            }
            result.push(Subsystem {
                description: copy_text(entry.desc, "subsystem description").ok()?,
                ident,
                id: entry.id,
                roms,
            });
        }
    }
    None
}

#[test]
fn registration_rejects_nonpersistent_standard_regions() {
    use retroflux_libretro_sys::*;
    for id in [
        RETRO_MEMORY_SYSTEM_RAM,
        RETRO_MEMORY_VIDEO_RAM,
        255,
        RETRO_MEMORY_SAVE_RAM,
        RETRO_MEMORY_RTC,
        256,
    ] {
        let memory = retro_subsystem_memory_info {
            extension: c"srm".as_ptr(),
            type_: id,
        };
        let rom = retro_subsystem_rom_info {
            desc: c"Cart".as_ptr(),
            valid_extensions: c"bin".as_ptr(),
            need_fullpath: false,
            block_extract: false,
            required: true,
            memory: &memory,
            num_memory: 1,
        };
        let table = [
            retro_subsystem_info {
                desc: c"Pair".as_ptr(),
                ident: c"pair".as_ptr(),
                roms: &rom,
                num_roms: 1,
                id: 1,
            },
            retro_subsystem_info {
                desc: std::ptr::null(),
                ident: std::ptr::null(),
                roms: std::ptr::null(),
                num_roms: 0,
                id: 0,
            },
        ];
        // SAFETY: All backing arrays and strings live through this call.
        let accepted = unsafe { copy(table.as_ptr()) }.is_some();
        assert_eq!(accepted, !(2..256).contains(&id), "memory id {id}");
    }
}

impl Subsystem {
    pub(super) fn prepare(
        &self,
        paths: &[Option<&Path>],
        system: &SystemInfo,
        overrides: &ContentOverrides,
    ) -> Result<Vec<Option<Content>>, CoreError> {
        if paths.len() != self.roms.len() {
            return Err(CoreError::Content(format!(
                "subsystem {} expects {} slots, got {}",
                self.ident,
                self.roms.len(),
                paths.len()
            )));
        }
        let mut ids = std::collections::BTreeSet::new();
        self.roms
            .iter()
            .zip(paths)
            .enumerate()
            .map(|(i, (rom, path))| {
                let Some(path) = path else {
                    if rom.required {
                        return Err(CoreError::Content(format!(
                            "slot {} ({}) is required",
                            i + 1,
                            rom.description
                        )));
                    }
                    return Ok(None);
                };
                for mem in &rom.memory {
                    if !ids.insert(mem.id) {
                        return Err(CoreError::Content(format!(
                            "ambiguous subsystem memory id {}",
                            mem.id
                        )));
                    }
                }
                let info = SystemInfo {
                    extensions: rom.extensions.clone(),
                    need_fullpath: rom.need_fullpath,
                    block_extract: rom.block_extract,
                    ..system.clone()
                };
                let content = Content::prepare(path, &info, overrides)?;
                if !content.matches(&info) {
                    return Err(CoreError::Content(format!(
                        "slot {} ({}) does not accept {}",
                        i + 1,
                        rom.description,
                        path.display()
                    )));
                }
                Ok(Some(content))
            })
            .collect()
    }
}
