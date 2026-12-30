use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char};
use std::ptr;

use retroflux_sdk::{
    Button, CoreOption, Device, Emulator, InputDescriptor, JoypadPort, OptionCategory,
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
    for input in inputs {
        let control = input.control;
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

// RetroArch 4e439082, runloop.c:4219 shallow-copies each port. Keep its nested array and
// strings alive until the next registration or deinit, even on load failure.
pub(super) struct ControllerChoices {
    _names: Vec<CString>,
    _choices: Vec<Vec<sys::retro_controller_description>>,
}

pub(super) fn register_controllers<E: Emulator>(
    env: sys::retro_environment_t,
    subclasses: &[&str],
) -> Option<ControllerChoices> {
    let env = env?;
    let inferred;
    let ports = if E::JOYPAD_PORTS.is_empty() {
        inferred = vec![JoypadPort::Pad("RetroPad"); joypad_ports(E::INPUT_DESCRIPTORS)?];
        &inferred[..]
    } else {
        E::JOYPAD_PORTS
    };
    // Keep subclass IDs stable even if a label cannot be exported.
    let mut names: Vec<_> = subclasses
        .iter()
        .take(256)
        .enumerate()
        .map(|(id, name)| {
            CString::new(*name).unwrap_or_else(|_| {
                CString::new(format!("Joypad subclass {id}")).expect("numeric label")
            })
        })
        .collect();
    let subclass_count = names.len();
    let mut choices = Vec::with_capacity(ports.len());
    let mut table = Vec::with_capacity(ports.len() + 1);
    for port in ports {
        let mut devices = Vec::new();
        match port {
            JoypadPort::Disconnected => devices.push(sys::retro_controller_description {
                desc: c"Disconnected".as_ptr(),
                id: sys::RETRO_DEVICE_NONE,
            }),
            JoypadPort::Pad(label) => {
                let name = CString::new(*label).ok()?;
                devices.push(sys::retro_controller_description {
                    desc: name.as_ptr(),
                    id: sys::RETRO_DEVICE_JOYPAD,
                });
                names.push(name);
                for (index, name) in names[..subclass_count].iter().enumerate() {
                    devices.push(sys::retro_controller_description {
                        desc: name.as_ptr(),
                        id: ((index as u32 + 1) << 8) | sys::RETRO_DEVICE_JOYPAD,
                    });
                }
            }
        }
        table.push(sys::retro_controller_info {
            types: devices.as_ptr(),
            num_types: devices.len() as u32,
        });
        choices.push(devices);
    }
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

    // All tables have passed the SDK's declaration checks before registration.
    fn build(options: &[CoreOption], categories: &[OptionCategory]) -> Option<Self> {
        let mut out = Self::default();
        for group in categories {
            let category = sys::retro_core_option_v2_category {
                key: out.string(group.key)?,
                desc: out.string(group.description)?,
                info: out.string(group.info)?,
            };
            out.categories.push(category);
        }
        // SAFETY: category terminator consists entirely of null pointers.
        out.categories.push(unsafe { std::mem::zeroed() });

        for option in options {
            // SAFETY: only pointers and arrays of pointer pairs; zero also
            // supplies the optional categorized overrides and value terminator.
            let mut def: sys::retro_core_option_v2_definition = unsafe { std::mem::zeroed() };
            def.key = out.string(option.key)?;
            def.desc = out.string(option.description)?;
            def.info = out.string(option.info)?;
            def.category_key = out.string(option.category)?;
            for (i, &value) in option.values.iter().enumerate() {
                def.values[i].value = out.string(value)?;
                def.values[i].label =
                    out.string(option.labels.get(i).copied().unwrap_or_default())?;
                if value == option.default {
                    def.default_value = def.values[i].value;
                }
            }
            out.definitions.push(def);
        }
        // SAFETY: the definition terminator has only null pointer fields and pairs.
        out.definitions.push(unsafe { std::mem::zeroed() });
        Some(out)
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
    let Some(mut options) = Options::build(E::OPTIONS, E::OPTION_CATEGORIES) else {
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

    use retroflux_sdk::{
        AnalogAxis, AnalogStick, AvInfo, Content, Control, CoreError, CoreInfo,
        FirmwareRequirement, FrameContext, LoadConfig, LoadContent, NativeSession, Step, Subsystem,
    };

    use super::*;
    use sys::{
        RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION as PROBE,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS as V1, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2 as V2,
        RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS as INPUT,
        RETRO_ENVIRONMENT_SET_VARIABLES as LEGACY,
    };

    const SPEED: CoreOption = CoreOption::new("speed", "Speed", "2", &["1", "2"])
        .labels(&["", "Fast"])
        .category("game")
        .info("Game speed");
    const GROUP: OptionCategory = OptionCategory {
        key: "game",
        description: "Gameplay",
        info: "Game settings",
    };
    const INPUT_DESC: InputDescriptor =
        InputDescriptor::analog(2, AnalogStick::Right, AnalogAxis::X, "Aim");

    const VALUES: [&str; 128] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
        "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46",
        "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61",
        "62", "63", "64", "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76",
        "77", "78", "79", "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91",
        "92", "93", "94", "95", "96", "97", "98", "99", "100", "101", "102", "103", "104", "105",
        "106", "107", "108", "109", "110", "111", "112", "113", "114", "115", "116", "117", "118",
        "119", "120", "121", "122", "123", "124", "125", "126", "127",
    ];

    const BAD_OPTION: u8 = 1;
    const BAD_EXTENSION: u8 = 2;
    const BAD_SUBSYSTEM: u8 = 3;
    const BAD_FIRMWARE: u8 = 4;
    const BAD_INPUT: u8 = 5;
    const BAD_LABELS: u8 = 6;

    struct Core<const COUNT: usize, const INVALID: u8 = 0>;
    impl<const COUNT: usize, const INVALID: u8> Emulator for Core<COUNT, INVALID> {
        const INFO: CoreInfo = CoreInfo {
            name: "Test",
            version: "1",
            extensions: if INVALID == BAD_EXTENSION {
                &["rom|bin"]
            } else {
                &[]
            },
            supports_no_content: true,
        };
        const SUBSYSTEMS: &'static [Subsystem] = if INVALID == BAD_SUBSYSTEM {
            &[Subsystem {
                id: 5,
                ident: "pair",
                description: "Pair",
                slots: &[],
            }]
        } else {
            &[]
        };
        const FIRMWARE: &'static [FirmwareRequirement] = if INVALID == BAD_FIRMWARE {
            &[FirmwareRequirement::optional("../boot", 1)]
        } else {
            &[]
        };
        const INPUT_DESCRIPTORS: &'static [InputDescriptor] = if INVALID == BAD_INPUT {
            &[INPUT_DESC, INPUT_DESC]
        } else {
            &[INPUT_DESC]
        };
        const OPTIONS: &'static [CoreOption] = match (COUNT, INVALID) {
            (_, BAD_OPTION) => &[CoreOption {
                description: "bad; spec",
                ..SPEED
            }],
            (_, BAD_LABELS) => &[SPEED.labels(&["one"])],
            (0, _) => &[],
            (2, _) => &[SPEED],
            _ => &[CoreOption::new(
                "speed",
                "Speed",
                "2",
                VALUES.first_chunk::<COUNT>().unwrap(),
            )],
        };
        const OPTION_CATEGORIES: &'static [OptionCategory] =
            if COUNT == 2 { &[GROUP] } else { &[] };
        fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
            unreachable!()
        }
        fn av_info(&self) -> AvInfo {
            unreachable!()
        }
        fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
            unreachable!()
        }
        fn reset(&mut self) -> Result<(), CoreError> {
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
                    LEGACY => {
                        let vars = data.cast::<sys::retro_variable>();
                        f.valid = (*vars.add(1)).key.is_null()
                            && matches((*vars).key, c"speed")
                            && matches((*vars).value, c"Speed; 2|1");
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
                            && matches(d.key, c"speed")
                            && matches(d.desc, c"Speed")
                            && matches(d.default_value, c"2")
                            && matches(d.values[0].value, c"1")
                            && d.values[0].label.is_null()
                            && matches(d.values[1].value, c"2")
                            && d.values[2].value.is_null()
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
    fn portable_choice_limit_reserves_a_terminator() {
        unsafe extern "C" fn check<const VERSION: u32>(cmd: u32, data: *mut c_void) -> bool {
            FRONTEND.with_borrow_mut(|f| {
                f.calls.push(cmd);
                // SAFETY: registration supplies a live payload for the command.
                unsafe {
                    let (values, default) = match cmd {
                        PROBE => {
                            data.cast::<u32>().write(VERSION);
                            return true;
                        }
                        LEGACY => {
                            let d = *data.cast::<sys::retro_variable>();
                            let choices = VALUES[..127]
                                .iter()
                                .copied()
                                .filter(|&v| v != "2")
                                .collect::<Vec<_>>()
                                .join("|");
                            f.valid = !d.value.is_null()
                                && CStr::from_ptr(d.value).to_bytes()
                                    == format!("Speed; 2|{choices}").as_bytes();
                            return true;
                        }
                        V1 => {
                            let d = *data.cast::<sys::retro_core_option_definition>();
                            (d.values, d.default_value)
                        }
                        V2 => {
                            let d = *(*data.cast::<sys::retro_core_options_v2>()).definitions;
                            (d.values, d.default_value)
                        }
                        _ => return false,
                    };
                    f.valid = !default.is_null()
                        && CStr::from_ptr(default) == c"2"
                        && values[..127].iter().zip(VALUES).all(|(v, text)| {
                            !v.value.is_null()
                                && CStr::from_ptr(v.value).to_bytes() == text.as_bytes()
                        })
                        && values[127].value.is_null()
                        && values[127].label.is_null();
                }
                true
            })
        }
        type Fits = Core<127>;
        type Full = Core<128>;
        thread_local! {
            static FITS: RefCell<crate::State<Fits>> = RefCell::default();
            static FULL: RefCell<crate::State<Full>> = RefCell::default();
        }
        retroflux_sdk::validate_declarations::<Fits>().unwrap();
        let error = NativeSession::<Full>::load(Content::None).err().unwrap();
        assert!(error.to_string().contains("127"));
        for env in [
            check::<0> as unsafe extern "C" fn(_, _) -> _,
            check::<1>,
            check::<2>,
        ] {
            advertise(&FITS, env);
            assert!(calls().valid);
            advertise(&FULL, env);
            assert_no_registration();
        }
    }

    fn advertise<E: Emulator>(
        state: &'static std::thread::LocalKey<RefCell<crate::State<E>>>,
        env: unsafe extern "C" fn(u32, *mut c_void) -> bool,
    ) {
        extern "C" fn noop() {}
        // SAFETY: Each fixture supplies a private TLS slot and static owner-thread callback.
        unsafe {
            let export = crate::Export::new(state, Some(crate::PixelFormat::Xrgb1555), noop, noop);
            export.register(crate::Callback::Environment(Some(env)));
            export.deinit();
        }
    }

    fn assert_no_registration() {
        assert_eq!(calls().calls, [sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE]);
    }

    #[test]
    fn only_dense_standard_joypad_declarations_imply_controller_choices() {
        let pad = InputDescriptor::button(0, Button::B, "Jump");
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
            register::<Core<0>>(Some(environment::<2, true>)),
            Registration::Skip
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT]);
        assert!(!f.description.is_null());
        assert_eq!(
            register::<Core<0>>(Some(environment::<2, true>)),
            Registration::Skip
        );
        assert_eq!(calls().description, f.description);
        // SAFETY: the core has not unloaded on the owner thread.
        assert_eq!(unsafe { CStr::from_ptr(f.description) }, c"Aim");
    }

    #[test]
    fn v2_category_rejection_does_not_request_legacy_fallback() {
        assert_eq!(
            register::<Core<2>>(Some(environment::<2, false>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V2]);
        assert!(f.valid);
        assert_eq!(
            register::<Core<2>>(Some(environment::<3, true>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V2]);
        assert!(f.valid);
    }

    #[test]
    fn v1_preserves_labels_and_default_and_allows_fallback() {
        assert_eq!(
            register::<Core<2>>(Some(environment::<1, true>)),
            Registration::Modern
        );
        let f = calls();
        assert_eq!(f.calls, [INPUT, PROBE, V1]);
        assert!(f.valid);
        assert_eq!(
            register::<Core<2>>(Some(environment::<1, false>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE, V1]);
        assert_eq!(
            register::<Core<2>>(Some(environment::<0, true>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE]);
        assert_eq!(
            register::<Core<2>>(Some(environment::<{ u32::MAX }, true>)),
            Registration::Legacy
        );
        assert_eq!(calls().calls, [INPUT, PROBE]);
    }

    #[test]
    fn legacy_registration_moves_the_default_first_without_labels() {
        thread_local! {
            static STATE: RefCell<crate::State<Core<2>>> = RefCell::default();
        }
        for env in [
            environment::<0, true> as unsafe extern "C" fn(_, _) -> _,
            environment::<1, false>,
        ] {
            advertise(&STATE, env);
            let f = calls();
            assert_eq!(f.calls.last(), Some(&LEGACY));
            assert!(f.valid);
        }
    }

    #[test]
    fn invalid_extensions_are_not_published_as_two_valid_entries() {
        type Invalid = Core<2, BAD_EXTENSION>;
        thread_local! {
            static STATE: RefCell<crate::State<Invalid>> = RefCell::default();
        }
        extern "C" fn noop() {}
        // SAFETY: private TLS slot dedicated to this export.
        static EXPORT: crate::Export<Invalid> =
            unsafe { crate::Export::new(&STATE, Some(crate::PixelFormat::Xrgb1555), noop, noop) };
        let mut info = std::mem::MaybeUninit::uninit();
        // SAFETY: system_info writes the whole struct and owns the strings for static lifetime.
        unsafe {
            EXPORT.system_info(info.as_mut_ptr());
            let info = info.assume_init();
            assert_eq!(CStr::from_ptr(info.valid_extensions), c"");
        }
    }

    #[test]
    fn invalid_tables_block_all_registration_and_native_construction() {
        macro_rules! rejected {
            ($invalid:ident) => {{
                thread_local! {
                    static STATE: RefCell<crate::State<Core<2, $invalid>>> = RefCell::default();
                }
                assert!(NativeSession::<Core<2, $invalid>>::load(Content::None).is_err());
                advertise(&STATE, environment::<0, false>);
                assert_no_registration();
                advertise(&STATE, environment::<2, true>);
                assert_no_registration();
            }};
        }
        rejected!(BAD_OPTION);
        rejected!(BAD_EXTENSION);
        rejected!(BAD_SUBSYSTEM);
        rejected!(BAD_FIRMWARE);
        rejected!(BAD_INPUT);
        rejected!(BAD_LABELS);
    }
}
