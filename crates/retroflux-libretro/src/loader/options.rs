use std::collections::{BTreeMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

use retroflux_core::Host;
use retroflux_libretro_sys::*;

use super::{callbacks, environment::Environment};

use crate::CoreError;

/// Owned core metadata and current selection. Values, not labels, are serialized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOption {
    pub key: String,
    pub description: String,
    pub info: Option<String>,
    /// Key of a registered category, if any.
    pub category: Option<String>,
    /// Optional shorter text for use inside the category.
    pub description_categorized: Option<String>,
    pub info_categorized: Option<String>,
    pub values: Vec<String>,
    /// Parallel to `values`; a missing label means to display the value itself.
    pub labels: Vec<Option<String>>,
    pub default: String,
    pub value: String,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOptionCategory {
    pub key: String,
    pub description: String,
    pub info: Option<String>,
}

#[derive(Default)]
struct Definitions {
    entries: Vec<CoreOption>,
    categories: Vec<CoreOptionCategory>,
}

pub(super) struct Options {
    definitions: Definitions,
    preferences: BTreeMap<String, String>,
    // Separate from definitions: old results survive edits, resets and re-registration.
    responses: HashSet<CString>,
    updated: bool,
    refreshing_display: bool,
    pub(super) display_pending: bool,
    display_callback: retro_core_options_update_display_callback_t,
}

pub(super) fn refresh_visibility(
    env: &mut Environment,
    host: Option<&mut Host<'_>>,
) -> Result<bool, CoreError> {
    let Some(callback) = env.options.display_callback else {
        return Ok(false);
    };
    env.options.display_pending = false;
    env.options.refreshing_display = true;
    let result = callbacks::invoke(env, host, false, || {
        // SAFETY: The core registered this callback for the active session;
        // invoke routes its environment calls without running a frame.
        unsafe { callback() }
    });
    env.options.refreshing_display = false;
    result
}

impl Options {
    pub(super) fn new(preferences: BTreeMap<String, String>) -> Self {
        Self {
            definitions: Definitions::default(),
            preferences,
            responses: HashSet::new(),
            updated: false,
            refreshing_display: false,
            display_pending: false,
            display_callback: None,
        }
    }

    pub(super) fn preferences(&self) -> &BTreeMap<String, String> {
        &self.preferences
    }

    pub(super) fn entries(&self) -> &[CoreOption] {
        &self.definitions.entries
    }

    pub(super) fn categories(&self) -> &[CoreOptionCategory] {
        &self.definitions.categories
    }

    pub(super) fn set(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        let invalid = |reason| CoreError::Option {
            key: key.to_owned(),
            reason,
        };
        let entry = self
            .definitions
            .entries
            .iter_mut()
            .find(|e| e.key == key)
            .ok_or_else(|| invalid("unknown key"))?;
        if !entry.values.iter().any(|v| v == value) {
            return Err(invalid("value not among the registered choices"));
        }
        if entry.value != value {
            entry.value = value.to_owned();
            self.updated = true;
            // Even a visibility callback can correct a choice. Queue another
            // pass for the next frame rather than recursively calling it.
            self.display_pending = self.display_callback.is_some();
        }
        self.preferences.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn response(&mut self, key: &str) -> *const c_char {
        let Some(entry) = self.entries().iter().find(|e| e.key == key) else {
            return ptr::null();
        };
        let value = CString::new(entry.value.as_str()).expect("registered C string");
        if let Some(existing) = self.responses.get(&value) {
            return existing.as_ptr();
        }
        let pointer = value.as_ptr();
        self.responses.insert(value);
        pointer
    }

    /// The caller guarantees the header's pointer contract for this command.
    pub(super) unsafe fn command(&mut self, cmd: u32, data: *mut c_void) -> bool {
        if cmd == RETRO_ENVIRONMENT_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK {
            // SAFETY: The core supplies a readable descriptor or null to unregister.
            let registration = unsafe {
                data.cast::<retro_core_options_update_display_callback>()
                    .as_ref()
            };
            self.display_callback = registration.and_then(|r| r.callback);
            self.display_pending = false;
            return true;
        }
        if data.is_null() {
            return match cmd {
                RETRO_ENVIRONMENT_GET_VARIABLE
                | RETRO_ENVIRONMENT_SET_VARIABLE
                | RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY => true,
                RETRO_ENVIRONMENT_SET_VARIABLES
                | RETRO_ENVIRONMENT_SET_CORE_OPTIONS
                | RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL
                | RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2
                | RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2_INTL => {
                    self.definitions = Definitions::default();
                    self.updated = false;
                    self.display_pending = false;
                    true
                }
                _ => false,
            };
        }
        // SAFETY: Non-null data has the named command's type and is valid for
        // this call. Only read input fields, never an uninitialized query result.
        let next = unsafe {
            match cmd {
                RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION => {
                    data.cast::<u32>().write(2);
                    return true;
                }
                RETRO_ENVIRONMENT_GET_VARIABLE => {
                    let query = data.cast::<retro_variable>();
                    (*query).value = text((*query).key).map_or(ptr::null(), |k| self.response(&k));
                    // Menu reads must not acknowledge changes on behalf of the game.
                    if !self.refreshing_display {
                        self.updated = false;
                    }
                    return true;
                }
                RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE => {
                    // The header measures changes since GET_VARIABLE, not since polling.
                    data.cast::<bool>().write(self.updated);
                    return true;
                }
                RETRO_ENVIRONMENT_SET_VARIABLE => {
                    let request = data.cast::<retro_variable>();
                    return match (text((*request).key), text((*request).value)) {
                        (Some(k), Some(v)) => self.set(&k, &v).is_ok(),
                        _ => false,
                    };
                }
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY => {
                    let display = data.cast::<retro_core_option_display>();
                    if let Some(key) = text((*display).key)
                        && let Some(entry) =
                            self.definitions.entries.iter_mut().find(|e| e.key == key)
                    {
                        entry.visible = (*display).visible;
                    }
                    return true;
                }
                RETRO_ENVIRONMENT_SET_VARIABLES => Definitions::legacy(data.cast()),
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS => Definitions::v1(data.cast()),
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2 => Definitions::v2(data.cast()),
                // No language negotiation: US is the authoritative complete set.
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL => {
                    Definitions::v1((*data.cast::<retro_core_options_intl>()).us)
                }
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2_INTL => {
                    Definitions::v2((*data.cast::<retro_core_options_v2_intl>()).us)
                }
                _ => return false,
            }
        };
        let Some(mut next) = next else { return false };
        let mut keys = HashSet::new();
        next.entries.retain_mut(|entry| {
            if let Some(value) = self.preferences.get(&entry.key)
                && entry.values.contains(value)
            {
                entry.value.clone_from(value);
            }
            keys.insert(entry.key.clone())
        });
        self.definitions = next;
        self.updated = false;
        self.display_pending = false;
        true
    }
}

// Bound work on sentinel arrays. As for all native callbacks, the open contract
// still requires readable arrays through the sentinel and terminated strings.
const MAX_ITEMS: usize = 4096;

unsafe fn text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: The caller supplies a readable C string. Never substitute lossy
    // text that might turn two different keys or choices into the same string.
    let value = unsafe { CStr::from_ptr(pointer) }.to_str().ok()?;
    (!value.is_empty()).then(|| value.to_owned())
}

impl CoreOption {
    fn new(key: String, description: String, default: String) -> Self {
        Self {
            key,
            description,
            info: None,
            category: None,
            description_categorized: None,
            info_categorized: None,
            values: Vec::new(),
            labels: Vec::new(),
            value: default.clone(),
            default,
            visible: true,
        }
    }

    unsafe fn modern(
        key: *const c_char,
        desc: *const c_char,
        info: *const c_char,
        default: *const c_char,
        values: *const retro_core_option_value,
    ) -> Option<Self> {
        // SAFETY: Both modern formats supply the same string fields and fixed
        // array. Stop at the sentinel without reading the unused tail, and
        // also accept a full array with no sentinel as required by the header.
        unsafe {
            let mut entry = Self::new(text(key)?, text(desc)?, text(default)?);
            entry.info = text(info);
            for i in 0..RETRO_NUM_CORE_OPTION_VALUES_MAX as usize {
                let item = values.add(i);
                if (*item).value.is_null() {
                    break;
                }
                entry.values.push(text((*item).value)?);
                entry.labels.push(text((*item).label));
            }
            // An unmatched modern default invalidates only this option.
            entry.values.contains(&entry.default).then_some(entry)
        }
    }
}

impl Definitions {
    unsafe fn legacy(items: *const retro_variable) -> Option<Self> {
        let mut next = Self::default();
        for i in 0..MAX_ITEMS {
            // SAFETY: SET_VARIABLES supplies a readable array through {NULL,NULL}.
            let (key, spec) = unsafe {
                let item = items.add(i);
                if (*item).key.is_null() {
                    return (*item).value.is_null().then_some(next);
                }
                (text((*item).key)?, text((*item).value)?)
            };
            let (desc, choices) = spec.split_once(';')?;
            let values: Vec<_> = choices
                .strip_prefix(' ')
                .unwrap_or(choices)
                .split('|')
                .map(str::to_owned)
                .collect();
            if desc.is_empty() || values.iter().any(String::is_empty) {
                return None;
            }
            let mut entry = CoreOption::new(key, desc.to_owned(), values.first()?.clone());
            entry.labels.resize(values.len(), None);
            entry.values = values;
            next.entries.push(entry);
        }
        None
    }

    unsafe fn v1(items: *const retro_core_option_definition) -> Option<Self> {
        if items.is_null() {
            return None;
        }
        let mut next = Self::default();
        for i in 0..MAX_ITEMS {
            // SAFETY: V1 supplies a terminated array. Check the key first so a
            // null key never requires reading any other field.
            unsafe {
                let d = items.add(i);
                if (*d).key.is_null() {
                    return Some(next);
                }
                // Also accept “values are all zero” as an empty choice list.
                // No valid option has zero choices. As in modern(), stop at
                // the first null value without inspecting its label or the tail.
                if (*d).values[0].value.is_null() {
                    return Some(next);
                }
                if let Some(entry) = CoreOption::modern(
                    (*d).key,
                    (*d).desc,
                    (*d).info,
                    (*d).default_value,
                    (&raw const (*d).values).cast(),
                ) {
                    next.entries.push(entry);
                }
            }
        }
        None
    }

    unsafe fn v2(options: *const retro_core_options_v2) -> Option<Self> {
        // SAFETY: The V2 descriptor points to sentinel-terminated categories
        // (optional) and definitions. Copy all metadata during this callback.
        unsafe {
            let options = options.as_ref()?;
            if options.definitions.is_null() {
                return None;
            }
            let mut next = Self::default();
            let mut category_keys = HashSet::new();
            if !options.categories.is_null() {
                for i in 0..MAX_ITEMS {
                    let c = options.categories.add(i);
                    if (*c).key.is_null() {
                        break;
                    }
                    if i == MAX_ITEMS - 1 {
                        return None;
                    }
                    if let (Some(key), Some(description)) = (text((*c).key), text((*c).desc))
                        && category_keys.insert(key.clone())
                    {
                        next.categories.push(CoreOptionCategory {
                            key,
                            description,
                            info: text((*c).info),
                        });
                    }
                }
            }
            for i in 0..MAX_ITEMS {
                let d = options.definitions.add(i);
                if (*d).key.is_null() {
                    return Some(next);
                }
                if let Some(mut entry) = CoreOption::modern(
                    (*d).key,
                    (*d).desc,
                    (*d).info,
                    (*d).default_value,
                    (&raw const (*d).values).cast(),
                ) {
                    entry.category =
                        text((*d).category_key).filter(|key| category_keys.contains(key));
                    if entry.category.is_some() {
                        entry.description_categorized = text((*d).desc_categorized);
                        entry.info_categorized = text((*d).info_categorized);
                    }
                    next.entries.push(entry);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
