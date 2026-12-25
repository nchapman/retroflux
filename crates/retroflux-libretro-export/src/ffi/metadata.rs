use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char};
use std::ptr;

use retroflux_sdk::{
    Button, CoreOption, Device, Emulator, InputDescriptor, OptionCategory, OptionMetadata,
};

use crate::sys;

// Unlike option strings, descriptor descriptions must survive until unload.
// Intern the static SDK strings on the export's owner thread so even repeated
// environment setup leaves previous pointers valid without unbounded growth.
thread_local! {
    static DESCRIPTIONS: RefCell<HashMap<&'static str, CString>> = RefCell::default();
}

fn descriptors(inputs: &[InputDescriptor]) -> Option<Vec<sys::retro_input_descriptor>> {
    let mut table = Vec::with_capacity(inputs.len() + 1);
    let mut controls = HashSet::new();
    for input in inputs {
        let control = input.control;
        if input.description.is_empty() || !controls.insert((input.port, control)) {
            return None;
        }
        let description = DESCRIPTIONS.with_borrow_mut(|strings| {
            let text = input.description;
            let string = match strings.entry(text) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(CString::new(text).ok()?),
            };
            Some(string.as_ptr())
        })?;
        table.push(sys::retro_input_descriptor {
            port: input.port,
            device: match control.device {
                Device::Joypad => sys::RETRO_DEVICE_JOYPAD,
                Device::Analog => sys::RETRO_DEVICE_ANALOG,
                Device::Mouse => sys::RETRO_DEVICE_MOUSE,
                Device::Keyboard => sys::RETRO_DEVICE_KEYBOARD,
                Device::Pointer => sys::RETRO_DEVICE_POINTER,
                Device::LightGun => sys::RETRO_DEVICE_LIGHTGUN,
            },
            index: control.index,
            id: control.id,
            description,
        });
    }
    // SAFETY: the ABI terminator contains only unsigned integers and a null pointer.
    table.push(unsafe { std::mem::zeroed() });
    Some(table)
}

// Input labels are not a general device manifest. Only infer a complete
// positional table when all validated labels describe ordinary RetroPads.
fn joypad_ports(inputs: &[InputDescriptor]) -> Option<usize> {
    let mut ports = HashSet::new();
    for input in inputs {
        let control = input.control;
        if control.device != Device::Joypad
            || control.index != 0
            || control.id >= Button::ALL.len() as u32
        {
            return None;
        }
        ports.insert(input.port);
    }
    // No guessing missing ports, or allocating by a potentially huge port ID.
    let count = ports.len();
    (count > 0 && ports.iter().all(|&port| (port as usize) < count)).then_some(count)
}

// RetroArch 1.22.2 shallow-copies each port. Keep its nested array and
// strings alive until the next registration or deinit, even on load failure.
pub(super) struct ControllerChoices {
    _names: Vec<CString>,
    _choices: Vec<sys::retro_controller_description>,
}

pub(super) fn register_controllers<E: Emulator>(
    env: sys::retro_environment_t,
    subclasses: &[&str],
) -> Option<ControllerChoices> {
    let env = env?;
    let count = joypad_ports(E::INPUT_DESCRIPTORS)?;
    // Keep subclass IDs stable even if a label cannot be exported.
    let names: Vec<_> = subclasses
        .iter()
        .take(256)
        .enumerate()
        .map(|(id, name)| {
            CString::new(*name).unwrap_or_else(|_| {
                CString::new(format!("Joypad subclass {id}")).expect("numeric label")
            })
        })
        .collect();
    let mut choices = vec![sys::retro_controller_description {
        desc: c"RetroPad".as_ptr(),
        id: sys::RETRO_DEVICE_JOYPAD,
    }];
    for (index, name) in names.iter().enumerate() {
        choices.push(sys::retro_controller_description {
            desc: name.as_ptr(),
            id: ((index as u32 + 1) << 8) | sys::RETRO_DEVICE_JOYPAD,
        });
    }
    let port = sys::retro_controller_info {
        types: choices.as_ptr(),
        num_types: choices.len() as u32,
    };
    let mut table = Vec::with_capacity(count + 1);
    table.resize(count, port);
    table.push(sys::retro_controller_info {
        types: ptr::null(),
        num_types: 0,
    });
    // SAFETY: the terminated table is readable through the callback.
    // Moving the returned vectors does not move their backing allocations.
    unsafe {
        env(
            sys::RETRO_ENVIRONMENT_SET_CONTROLLER_INFO,
            table.as_mut_ptr().cast(),
        )
    };
    Some(ControllerChoices {
        _names: names,
        _choices: choices,
    })
}

#[derive(Default)]
struct Options {
    strings: Vec<CString>,
    categories: Vec<sys::retro_core_option_v2_category>,
    definitions: Vec<sys::retro_core_option_v2_definition>,
}

impl Options {
    fn string(&mut self, text: &str) -> Option<*const c_char> {
        if text.is_empty() {
            return Some(ptr::null());
        }
        let s = CString::new(text).ok()?;
        let p = s.as_ptr();
        self.strings.push(s);
        Some(p)
    }

    // Registration precedes NativeSession::load and its SDK validation. Never
    // submit a partial table or silently truncate a fixed-size values array.
    fn build(
        options: &[CoreOption],
        categories: &[OptionCategory],
        metadata: &[OptionMetadata],
    ) -> Option<Self> {
        let mut out = Self::default();
        let mut groups = HashSet::new();
        for group in categories {
            if group.key.is_empty() || group.description.is_empty() || !groups.insert(group.key) {
                return None;
            }
            let category = sys::retro_core_option_v2_category {
                key: out.string(group.key)?,
                desc: out.string(group.description)?,
                info: out.string(group.info)?,
            };
            out.categories.push(category);
        }
        // SAFETY: category terminator consists entirely of null pointers.
        out.categories.push(unsafe { std::mem::zeroed() });

        let mut by_key = HashMap::new();
        for meta in metadata {
            if (!meta.category.is_empty() && !groups.contains(meta.category))
                || by_key.insert(meta.key, meta).is_some()
            {
                return None;
            }
        }
        let mut keys = HashSet::new();
        for option in options {
            let meta = by_key.remove(option.key);
            let labels = meta.map_or(&[][..], |m| m.labels);
            // SAFETY: only pointers and arrays of pointer pairs; zero also
            // supplies the optional categorized overrides and value terminator.
            let mut def: sys::retro_core_option_v2_definition = unsafe { std::mem::zeroed() };
            if option.key.is_empty()
                || !keys.insert(option.key)
                || option.description.is_empty()
                || option.description.contains(';')
                || option.values.len() > def.values.len()
                || (!labels.is_empty() && labels.len() != option.values.len())
                || !option.values.contains(&option.default)
            {
                return None;
            }
            def.key = out.string(option.key)?;
            def.desc = out.string(option.description)?;
            if let Some(m) = meta {
                def.info = out.string(m.info)?;
                def.category_key = out.string(m.category)?;
            }
            let mut seen = HashSet::new();
            for (i, &value) in option.values.iter().enumerate() {
                if value.is_empty() || value.contains('|') || !seen.insert(value) {
                    return None;
                }
                def.values[i].value = out.string(value)?;
                def.values[i].label = out.string(labels.get(i).copied().unwrap_or_default())?;
                if value == option.default {
                    def.default_value = def.values[i].value;
                }
            }
            out.definitions.push(def);
        }
        // SAFETY: the definition terminator has only null pointer fields and pairs.
        out.definitions.push(unsafe { std::mem::zeroed() });
        by_key.is_empty().then_some(out)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Registration {
    Skip,
    Legacy,
    Modern,
}

pub(super) fn register<E: Emulator>(env: sys::retro_environment_t) -> Registration {
    let Some(env) = env else {
        return Registration::Skip;
    };
    if !E::INPUT_DESCRIPTORS.is_empty()
        && let Some(mut table) = descriptors(E::INPUT_DESCRIPTORS)
    {
        // SAFETY: the terminated array lives through this callback, and each
        // description is retained independently through unload.
        unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS,
                table.as_mut_ptr().cast(),
            )
        };
    }
    if E::OPTIONS.is_empty() {
        return Registration::Skip;
    }
    // Validate once before choosing either encoding. In particular, never
    // fall back to a delimiter-based table after rejecting malformed options.
    let Some(mut options) = Options::build(E::OPTIONS, E::OPTION_CATEGORIES, E::OPTION_METADATA)
    else {
        return Registration::Skip;
    };
    let mut version = 0u32;
    // SAFETY: the registered callback writes one unsigned version synchronously.
    let supported = unsafe {
        env(
            sys::RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION,
            ptr::from_mut(&mut version).cast(),
        )
    };
    if !supported || version == 0 {
        return Registration::Legacy;
    }
    if version >= 2 {
        let mut table = sys::retro_core_options_v2 {
            categories: options.categories.as_mut_ptr(),
            definitions: options.definitions.as_mut_ptr(),
        };
        // SAFETY: the frontend copies the terminated arrays and strings before
        // returning. The result reports category support, not registration.
        unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2,
                ptr::from_mut(&mut table).cast(),
            )
        };
        Registration::Modern
    } else {
        let mut table: Vec<_> = options
            .definitions
            .iter()
            .map(|d| sys::retro_core_option_definition {
                key: d.key,
                desc: d.desc,
                info: d.info,
                values: d.values,
                default_value: d.default_value,
            })
            .collect();
        // SAFETY: conversion includes the sentinel, and options owns all strings
        // until the frontend has copied the v1 definitions.
        if unsafe {
            env(
                sys::RETRO_ENVIRONMENT_SET_CORE_OPTIONS,
                table.as_mut_ptr().cast(),
            )
        } {
            Registration::Modern
        } else {
            Registration::Legacy
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, c_void};

    use retroflux_sdk::{AvInfo, Content, Control, CoreError, CoreInfo, FrameContext, Step};

    use super::*;
    use sys::{
        RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION as PROBE,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS as V1, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2 as V2,
        RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS as INPUT,
    };

    const SPEED: CoreOption = CoreOption {
        key: "speed",
        description: "Speed",
        default: "2",
        values: &["1", "2"],
    };
    const GROUP: OptionCategory = OptionCategory {
        key: "game",
        description: "Gameplay",
        info: "Game settings",
    };
    const META: OptionMetadata = OptionMetadata {
        key: "speed",
        category: "game",
        info: "Game speed",
        labels: &["", "Fast"],
    };
    const INPUT_DESC: InputDescriptor = InputDescriptor {
        port: 2,
        control: Control {
            device: Device::Analog,
            index: 1,
            id: 0,
        },
        description: "Aim",
    };

    struct Core<const OPTIONS: bool, const INVALID: bool = false>;
    impl<const OPTIONS: bool, const INVALID: bool> Emulator for Core<OPTIONS, INVALID> {
        const INFO: CoreInfo = CoreInfo {
            name: "Test",
            version: "1",
            extensions: &[],
            supports_no_content: true,
        };
        const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &[INPUT_DESC];
        const OPTIONS: &'static [CoreOption] = if INVALID {
            &[CoreOption {
                description: "bad; spec",
                ..SPEED
            }]
        } else if OPTIONS {
            &[SPEED]
        } else {
            &[]
        };
        const OPTION_METADATA: &'static [OptionMetadata] = if OPTIONS { &[META] } else { &[] };
        const OPTION_CATEGORIES: &'static [OptionCategory] = if OPTIONS { &[GROUP] } else { &[] };
        fn load(_: Content<'_>) -> Result<Self, CoreError> {
            unreachable!()
        }
        fn av_info(&self) -> AvInfo {
            unreachable!()
        }
        fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
            unreachable!()
        }
        fn reset(&mut self) {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct Frontend {
        calls: Vec<u32>,
        description: *const c_char,
        valid: bool,
    }
    thread_local! {
        static FRONTEND: RefCell<Frontend> = RefCell::default();
    }

    unsafe extern "C" fn environment<const VERSION: u32, const ACCEPT: bool>(
        cmd: u32,
        data: *mut c_void,
    ) -> bool {
        FRONTEND.with_borrow_mut(|f| {
            f.calls.push(cmd);
            // SAFETY: registration passes the command's live payload. The fixture
            // has one descriptor, category, and option, each with a sentinel.
            unsafe {
                let matches = |p: *const c_char, expected: &CStr| {
                    !p.is_null() && CStr::from_ptr(p) == expected
                };
                match cmd {
                    INPUT => {
                        let input = data.cast::<sys::retro_input_descriptor>();
                        let d = *input;
                        if (d.port, d.device, d.index, d.id) == (2, sys::RETRO_DEVICE_ANALOG, 1, 0)
                            && (*input.add(1)).description.is_null()
                        {
                            f.description = d.description;
                        }
                    }
                    PROBE => {
                        data.cast::<u32>().write(VERSION);
                        return VERSION != u32::MAX;
                    }
                    V1 => {
                        let defs = data.cast::<sys::retro_core_option_definition>();
                        let d = *defs;
                        f.valid = (*defs.add(1)).key.is_null()
                            && matches(d.key, c"speed")
                            && matches(d.desc, c"Speed")
                            && matches(d.info, c"Game speed")
                            && matches(d.default_value, c"2")
                            && matches(d.values[0].value, c"1")
                            && d.values[0].label.is_null()
                            && matches(d.values[1].label, c"Fast")
                            && d.values[2].value.is_null();
                    }
                    V2 => {
                        let table = *data.cast::<sys::retro_core_options_v2>();
                        let group = *table.categories;
                        let d = *table.definitions;
                        f.valid = (*table.categories.add(1)).key.is_null()
                            && (*table.definitions.add(1)).key.is_null()
                            && matches(group.key, c"game")
                            && matches(group.desc, c"Gameplay")
                            && matches(group.info, c"Game settings")
                            && matches(d.category_key, c"game")
                            && matches(d.info, c"Game speed")
                            && matches(d.values[1].label, c"Fast");
                    }
                    _ => return false,
                }
            }
            ACCEPT
        })
    }

    fn calls() -> Frontend {
        FRONTEND.take()
    }

    #[test]
    fn only_dense_standard_joypad_declarations_imply_controller_choices() {
        let pad = InputDescriptor {
            port: 0,
            control: Button::B.control(),
            description: "Jump",
        };
        assert_eq!(joypad_ports(&[pad]), Some(1));
        assert_eq!(joypad_ports(&[]), None);
        let custom = |index, id| InputDescriptor {
            control: Control {
                device: Device::Joypad,
                index,
                id,
            },
            ..pad
        };
        for other in [
            InputDescriptor {
                port: 0,
                ..INPUT_DESC
            },
            InputDescriptor { port: 2, ..pad },
            InputDescriptor {
                port: u32::MAX,
                ..pad
            },
            custom(1, 0),
            custom(0, 16),
            custom(0, sys::RETRO_DEVICE_ID_JOYPAD_MASK),
        ] {
            assert_eq!(joypad_ports(&[other]), None);
            assert_eq!(joypad_ports(&[pad, other]), None);
        }
    }

    #[test]
    fn descriptors_outlive_registration_without_probing_empty_options() {
        assert_eq!(
            register::<Core<false>>(Some(environment::<2, true>)),
            Registration::Skip
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT]);
        assert!(!f.description.is_null());
        assert_eq!(
            register::<Core<false>>(Some(environment::<2, true>)),
            Registration::Skip
        );
        assert_eq!(calls().description, f.description);
        // SAFETY: the core has not unloaded on the owner thread.
        assert_eq!(unsafe { CStr::from_ptr(f.description) }, c"Aim");
    }

    #[test]
    fn v2_category_rejection_does_not_request_legacy_fallback() {
        assert_eq!(
            register::<Core<true>>(Some(environment::<2, false>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V2]);
        assert!(f.valid);
        assert_eq!(
            register::<Core<true>>(Some(environment::<3, true>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V2]);
        assert!(f.valid);
    }

    #[test]
    fn v1_preserves_labels_and_default_and_allows_fallback() {
        assert_eq!(
            register::<Core<true>>(Some(environment::<1, true>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V1]);
        assert!(f.valid);
        assert_eq!(
            register::<Core<true>>(Some(environment::<1, false>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE, V1]);
        assert_eq!(
            register::<Core<true>>(Some(environment::<0, true>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE]);
        assert_eq!(
            register::<Core<true>>(Some(environment::<{ u32::MAX }, true>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE]);
    }

    #[test]
    fn malformed_options_do_not_leak_through_legacy_fallback() {
        thread_local! {
            static STATE: RefCell<crate::State<Core<true, true>>> = RefCell::default();
        }
        extern "C" fn noop() {}
        // SAFETY: This export has exclusive access to its own TLS slot.
        let export =
            unsafe { crate::Export::new(&STATE, Some(crate::PixelFormat::Xrgb1555), noop, noop) };
        for env in [
            environment::<0, false> as unsafe extern "C" fn(_, _) -> _,
            environment::<2, true>,
        ] {
            // SAFETY: Static owner-thread callback, no content loaded.
            unsafe { export.register(crate::Callback::Environment(Some(env))) };
            export.deinit();
            assert!(
                !calls()
                    .calls
                    .contains(&sys::RETRO_ENVIRONMENT_SET_VARIABLES)
            );
        }
    }

    #[test]
    fn invalid_static_tables_are_rejected_before_submission() {
        for option in [
            CoreOption {
                values: &["2"; 129],
                ..SPEED
            },
            CoreOption {
                default: "3",
                ..SPEED
            },
            CoreOption {
                key: "a\0b",
                ..SPEED
            },
        ] {
            assert!(Options::build(&[option], &[], &[]).is_none());
        }
        for meta in [
            OptionMetadata {
                labels: &["one"],
                ..META
            },
            OptionMetadata {
                category: "missing",
                ..META
            },
            OptionMetadata {
                info: "a\0b",
                ..META
            },
        ] {
            assert!(Options::build(&[SPEED], &[GROUP], &[meta]).is_none());
        }
        assert!(
            descriptors(&[InputDescriptor {
                description: "a\0b",
                ..INPUT_DESC
            }])
            .is_none()
        );
    }
}
