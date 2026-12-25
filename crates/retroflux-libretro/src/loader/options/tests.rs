use super::*;
use crate::Directories;
use crate::loader::environment::Environment;

fn environment(preferences: &[(&str, &str)]) -> Environment {
    Environment::new(
        Directories {
            system: ".".into(),
            save: ".".into(),
        },
        preferences
            .iter()
            .map(|&(k, v)| (k.into(), v.into()))
            .collect(),
    )
    .unwrap()
}

// Exercise dispatch, including its handling of null pointers and unsupported calls.
macro_rules! request {
    ($env:expr, $command:ident, $arg:expr) => {{
        let data = ptr::from_mut(&mut $arg).cast();
        // SAFETY: Each fixture pairs the command with the matching live ABI
        // object, keeping all nested arrays and strings alive for the call.
        unsafe { $env.command(None, false, $command, data) }
    }};
}

fn null(env: &mut Environment, command: u32) -> bool {
    // SAFETY: The adapter checks for null before accessing command data.
    unsafe { env.command(None, false, command, ptr::null_mut()) }
}

fn updated(env: &mut Environment) -> bool {
    let mut flag = false;
    assert!(request!(env, RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE, flag));
    flag
}

fn query(env: &mut Environment, key: &CStr) -> *const c_char {
    let mut var = retro_variable {
        key: key.as_ptr(),
        value: c"untouched".as_ptr(),
    };
    assert!(request!(env, RETRO_ENVIRONMENT_GET_VARIABLE, var));
    var.value
}

const END: retro_variable = retro_variable {
    key: ptr::null(),
    value: ptr::null(),
};
const KEY: &CStr = c"mode";

#[test]
fn frontend_reports_english_and_no_username() {
    let mut env = environment(&[]);
    let mut language = RETRO_LANGUAGE_FRENCH;
    let mut username = c"untouched".as_ptr();
    assert!(request!(env, RETRO_ENVIRONMENT_GET_LANGUAGE, language));
    assert_eq!(language, RETRO_LANGUAGE_ENGLISH);
    assert!(request!(env, RETRO_ENVIRONMENT_GET_USERNAME, username));
    assert!(username.is_null());
}

#[test]
fn preferences_are_applied_at_registration_and_updates_survive_polls_until_read() {
    let mut env = environment(&[("mode", "fast"), ("missing", "x")]);
    let mut version = 0_u32;
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION,
        version
    ));
    assert_eq!(version, 2);
    let mut definitions = [
        retro_variable {
            key: KEY.as_ptr(),
            value: c"Speed; slow|fast".as_ptr(),
        },
        END,
    ];
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    assert_eq!(env.options.entries()[0].default, "slow");
    assert!(!updated(&mut env));
    let first = query(&mut env, KEY);
    assert!(!first.is_null());
    env.options.set("mode", "fast").unwrap();
    assert!(!updated(&mut env));
    env.options.set("mode", "slow").unwrap();
    for command in [
        RETRO_ENVIRONMENT_GET_VARIABLE,
        RETRO_ENVIRONMENT_SET_VARIABLE,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY,
    ] {
        assert!(null(&mut env, command));
    }
    assert!(updated(&mut env));
    assert!(updated(&mut env));
    let second = query(&mut env, KEY);
    assert!(!second.is_null());
    assert!(!updated(&mut env));
    let mut change = retro_variable {
        key: KEY.as_ptr(),
        value: first,
    };
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLE, change));
    assert!(updated(&mut env));
    assert_eq!(env.options.entries()[0].value, "fast");
    assert_eq!(query(&mut env, KEY), first);
    assert!(!updated(&mut env));
    assert!(null(&mut env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS));
    assert!(env.options.entries().is_empty());
    assert!(query(&mut env, KEY).is_null());
    definitions[0].value = c"Speed; normal|turbo".as_ptr();
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    assert_eq!(env.options.entries()[0].value, "normal");
    assert!(!query(&mut env, KEY).is_null());
    // SAFETY: Both GET results must remain readable even after removing the definitions.
    unsafe {
        assert_eq!(CStr::from_ptr(first), c"fast");
        assert_eq!(CStr::from_ptr(second), c"slow");
    }
}

#[test]
fn replacing_or_removing_options_starts_with_no_pending_update() {
    for command in [
        RETRO_ENVIRONMENT_SET_VARIABLES,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2_INTL,
    ] {
        let mut env = environment(&[]);
        let mut definitions = [
            retro_variable {
                key: KEY.as_ptr(),
                value: c"Speed; slow|fast".as_ptr(),
            },
            END,
        ];
        assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
        env.options.set("mode", "fast").unwrap();
        assert!(null(&mut env, command));
        assert!(env.options.entries().is_empty());
        assert!(!updated(&mut env));
        assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
        assert_eq!(env.options.entries()[0].value, "fast");
        env.options.set("mode", "slow").unwrap();
        assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
        assert!(!updated(&mut env));
    }
}

#[test]
fn malformed_legacy_replacements_and_invalid_changes_leave_existing_selection_alone() {
    let mut env = environment(&[]);
    let mut definitions = [
        retro_variable {
            key: KEY.as_ptr(),
            value: c"Speed; slow|fast".as_ptr(),
        },
        END,
    ];
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    for value in [
        ptr::null(),
        c"bad".as_ptr(),
        c"bad; a||b".as_ptr(),
        c"bad; \xff".as_ptr(),
    ] {
        definitions[0].value = value;
        assert!(!request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    }
    for (key, value) in [
        (ptr::null(), c"fast".as_ptr()),
        (c"".as_ptr(), c"fast".as_ptr()),
        (c"missing".as_ptr(), c"fast".as_ptr()),
        (KEY.as_ptr(), ptr::null()),
        (KEY.as_ptr(), c"".as_ptr()),
        (KEY.as_ptr(), c"FAST".as_ptr()),
        (KEY.as_ptr(), c"\xff".as_ptr()),
    ] {
        let mut var = retro_variable { key, value };
        assert!(!request!(env, RETRO_ENVIRONMENT_SET_VARIABLE, var));
    }
    assert!(env.options.set("missing", "fast").is_err());
    assert!(env.options.set("mode", "unknown").is_err());
    assert_eq!(env.options.entries()[0].value, "slow");
    assert!(!updated(&mut env));
    assert!(query(&mut env, c"missing").is_null());
    assert!(!null(&mut env, RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE));
    assert!(!null(&mut env, RETRO_ENVIRONMENT_GET_CORE_OPTIONS_VERSION));
}

const EMPTY: retro_core_option_value = retro_core_option_value {
    value: ptr::null(),
    label: ptr::null(),
};
const V1_END: retro_core_option_definition = retro_core_option_definition {
    key: ptr::null(),
    desc: ptr::null(),
    info: ptr::null(),
    values: [EMPTY; RETRO_NUM_CORE_OPTION_VALUES_MAX as usize],
    default_value: ptr::null(),
};

#[test]
fn v1_empty_values_end_registration_even_with_a_non_null_key() {
    let mut env = environment(&[]);
    let mut valid = retro_core_option_definition {
        key: KEY.as_ptr(),
        desc: c"Mode".as_ptr(),
        default_value: c"fast".as_ptr(),
        ..V1_END
    };
    valid.values[0].value = valid.default_value;
    let mut definitions = [
        valid,
        retro_core_option_definition {
            key: c"end".as_ptr(),
            values: V1_END.values,
            ..valid
        },
        retro_core_option_definition {
            key: c"canary".as_ptr(),
            ..valid
        },
        V1_END,
    ];
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS,
        definitions
    ));
    assert!(!query(&mut env, KEY).is_null());
    assert!(query(&mut env, c"canary").is_null());
}

#[test]
fn v1_full_array_stale_preference_and_invalid_defaults_in_both_interfaces() {
    let mut env = environment(&[("mode", "retired")]);
    let choices: Vec<_> = (0..RETRO_NUM_CORE_OPTION_VALUES_MAX)
        .map(|i| CString::new(i.to_string()).unwrap())
        .collect();
    let valid = retro_core_option_definition {
        key: KEY.as_ptr(),
        desc: c"Mode".as_ptr(),
        info: c"Choose one".as_ptr(),
        values: std::array::from_fn(|i| retro_core_option_value {
            value: choices[i].as_ptr(),
            ..EMPTY
        }),
        default_value: choices.last().unwrap().as_ptr(),
    };
    let mut definitions = [
        retro_core_option_definition {
            key: c"bad".as_ptr(),
            default_value: c"absent".as_ptr(),
            ..valid
        },
        valid,
        V1_END,
    ];
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS,
        definitions
    ));
    assert_eq!(env.options.entries().len(), 1);
    assert_eq!(env.options.entries()[0].value, "127");
    env.options.set("mode", "5").unwrap();
    let mut local = [
        retro_core_option_definition {
            desc: c"Mode local".as_ptr(),
            ..valid
        },
        V1_END,
    ];
    let mut intl = retro_core_options_intl {
        us: definitions.as_mut_ptr(),
        local: ptr::null_mut(),
    };
    assert!(request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL, intl));
    assert_eq!(env.options.entries()[0].value, "5");
    intl.local = local.as_mut_ptr();
    assert!(request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL, intl));
    drop(choices);
    let entry = &env.options.entries()[0];
    assert_eq!(
        entry.values.len(),
        RETRO_NUM_CORE_OPTION_VALUES_MAX as usize
    );
    assert_eq!(entry.description, "Mode");
    assert_eq!(entry.value, "5");
    assert_eq!(entry.info.as_deref(), Some("Choose one"));
    intl.us = ptr::null_mut();
    assert!(!request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_INTL,
        intl
    ));
    assert_eq!(env.options.entries().len(), 1);
}

#[test]
fn v2_copies_us_metadata_resolves_categories_and_keeps_hidden_values_available() {
    let mut env = environment(&[]);
    let mut categories = [
        retro_core_option_v2_category {
            key: c"video".as_ptr(),
            desc: c"Video".as_ptr(),
            info: c"Display settings".as_ptr(),
        },
        retro_core_option_v2_category {
            key: ptr::null(),
            desc: ptr::null(),
            info: ptr::null(),
        },
    ];
    // SAFETY: All fields are raw pointers (including the nested value pairs).
    let end: retro_core_option_v2_definition = unsafe { std::mem::zeroed() };
    let mut valid = retro_core_option_v2_definition {
        key: KEY.as_ptr(),
        desc: c"Video Mode".as_ptr(),
        desc_categorized: c"Mode".as_ptr(),
        category_key: categories[0].key,
        info_categorized: c"Select mode".as_ptr(),
        default_value: c"1".as_ptr(),
        ..end
    };
    let label = CString::new("On").unwrap();
    valid.values[0] = retro_core_option_value {
        value: c"0".as_ptr(),
        ..EMPTY
    };
    valid.values[1] = retro_core_option_value {
        value: c"1".as_ptr(),
        label: label.as_ptr(),
    };
    let mut definitions = [
        valid,
        retro_core_option_v2_definition {
            key: c"other".as_ptr(),
            category_key: c"unknown".as_ptr(),
            ..valid
        },
        end,
    ];
    let mut set = retro_core_options_v2 {
        categories: categories.as_mut_ptr(),
        definitions: definitions.as_mut_ptr(),
    };
    assert!(request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2, set));
    assert_eq!(env.options.entries()[1].category, None);
    assert!(null(&mut env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2));
    assert!(env.options.categories().is_empty());
    let mut translated = [valid, end];
    translated[0].desc = c"Mode vidéo".as_ptr();
    translated[0].default_value = c"0".as_ptr();
    translated[0].values[1].label = c"Activé".as_ptr();
    let mut local = retro_core_options_v2 {
        categories: ptr::null_mut(),
        definitions: translated.as_mut_ptr(),
    };
    let mut intl = retro_core_options_v2_intl {
        us: &raw mut set,
        local: ptr::null_mut(),
    };
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2_INTL,
        intl
    ));
    assert_eq!(env.options.entries()[0].description, "Video Mode");
    intl.local = &raw mut local;
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2_INTL,
        intl
    ));
    drop(label);
    assert_eq!(
        env.options.categories()[0].info.as_deref(),
        Some("Display settings")
    );
    let entry = &env.options.entries()[0];
    assert_eq!(entry.category.as_deref(), Some("video"));
    assert_eq!(entry.description, "Video Mode");
    assert_eq!(entry.value, "1");
    assert_eq!(entry.description_categorized.as_deref(), Some("Mode"));
    assert_eq!(entry.info_categorized.as_deref(), Some("Select mode"));
    assert_eq!(entry.labels, [None, Some("On".into())]);
    assert!(entry.visible);
    let mut display = retro_core_option_display {
        key: KEY.as_ptr(),
        visible: false,
    };
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY,
        display
    ));
    assert!(!env.options.entries()[0].visible);
    assert!(!updated(&mut env));
    assert!(!query(&mut env, KEY).is_null());
}

#[test]
fn v2_missing_table_keeps_edits_but_invalid_defaults_filter_the_replacement() {
    let mut env = environment(&[]);
    // SAFETY: All fields are raw pointers (including the nested value pairs).
    let end: retro_core_option_v2_definition = unsafe { std::mem::zeroed() };
    let mut definitions = [end, end];
    definitions[0].key = KEY.as_ptr();
    definitions[0].desc = c"Mode".as_ptr();
    definitions[0].values[0].value = c"slow".as_ptr();
    definitions[0].values[1].value = c"fast".as_ptr();
    definitions[0].default_value = c"slow".as_ptr();
    let mut set = retro_core_options_v2 {
        categories: ptr::null_mut(),
        definitions: definitions.as_mut_ptr(),
    };
    assert!(request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2, set));
    env.options.set("mode", "fast").unwrap();
    set.definitions = ptr::null_mut();
    assert!(!request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2, set));
    assert_eq!(env.options.entries()[0].value, "fast");
    assert!(updated(&mut env));

    definitions[0].default_value = c"missing".as_ptr();
    set.definitions = definitions.as_mut_ptr();
    assert!(request!(env, RETRO_ENVIRONMENT_SET_CORE_OPTIONS_V2, set));
    assert!(env.options.entries().is_empty());
    assert!(!updated(&mut env));
}

#[test]
fn a_visibility_callback_can_schedule_another_refresh_without_recursing() {
    unsafe extern "C" fn normalize() -> bool {
        let mut query = retro_variable {
            key: KEY.as_ptr(),
            value: ptr::null(),
        };
        // SAFETY: All command payloads live through the synchronous callback.
        unsafe {
            if !callbacks::environment(RETRO_ENVIRONMENT_GET_VARIABLE, (&raw mut query).cast())
                || query.value.is_null()
            {
                return false;
            }
            let mut display = retro_core_option_display {
                key: KEY.as_ptr(),
                visible: CStr::from_ptr(query.value) == c"slow",
            };
            callbacks::environment(
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY,
                (&raw mut display).cast(),
            );
            query.value = c"fast".as_ptr();
            callbacks::environment(RETRO_ENVIRONMENT_SET_VARIABLE, (&raw mut query).cast())
        }
    }
    let mut env = environment(&[]);
    let mut definitions = [
        retro_variable {
            key: KEY.as_ptr(),
            value: c"Speed; slow|fast".as_ptr(),
        },
        END,
    ];
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    let mut registration = retro_core_options_update_display_callback {
        callback: Some(normalize),
    };
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK,
        registration
    ));
    assert!(refresh_visibility(&mut env, None).unwrap());
    assert!(env.options.entries()[0].visible);
    assert_eq!(env.options.entries()[0].value, "fast");
    callbacks::run(&mut env, None, || ()).unwrap();
    assert!(!env.options.entries()[0].visible);
    assert!(updated(&mut env));
    assert!(!env.options.display_pending);
}

#[test]
fn display_refresh_reads_edits_without_consuming_the_games_update() {
    unsafe extern "C" fn refresh() -> bool {
        let mut query = retro_variable {
            key: KEY.as_ptr(),
            value: ptr::null(),
        };
        // SAFETY: Both descriptors live through their synchronous calls. A non-null
        // query result is a terminated string owned by the active environment.
        unsafe {
            if !callbacks::environment(RETRO_ENVIRONMENT_GET_VARIABLE, (&raw mut query).cast())
                || query.value.is_null()
            {
                return false;
            }
            let mut display = retro_core_option_display {
                key: c"detail".as_ptr(),
                visible: CStr::from_ptr(query.value) != c"fast",
            };
            callbacks::environment(
                RETRO_ENVIRONMENT_SET_CORE_OPTIONS_DISPLAY,
                (&raw mut display).cast(),
            )
        }
    }

    let mut env = environment(&[]);
    assert!(!refresh_visibility(&mut env, None).unwrap());
    let mut registration = retro_core_options_update_display_callback {
        callback: Some(refresh),
    };
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK,
        registration
    ));
    let mut definitions = [
        retro_variable {
            key: KEY.as_ptr(),
            value: c"Speed; slow|fast".as_ptr(),
        },
        retro_variable {
            key: c"detail".as_ptr(),
            value: c"Detail; low|high".as_ptr(),
        },
        END,
    ];
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    env.options.set("mode", "fast").unwrap();
    assert!(refresh_visibility(&mut env, None).unwrap());
    assert!(!env.options.entries()[1].visible);
    assert!(updated(&mut env));
    assert!(!query(&mut env, KEY).is_null());
    assert!(!updated(&mut env));
    // A core hotkey changes the same option during retro_run. The display
    // callback must see the change without consuming the game's update.
    let mut change = retro_variable {
        key: KEY.as_ptr(),
        value: c"slow".as_ptr(),
    };
    let changed = callbacks::run(&mut env, None, || {
        // SAFETY: A live variable with two static strings.
        unsafe { callbacks::environment(RETRO_ENVIRONMENT_SET_VARIABLE, (&raw mut change).cast()) }
    })
    .unwrap();
    assert!(changed);
    assert!(env.options.entries()[1].visible);
    assert!(updated(&mut env));
    assert!(null(
        &mut env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK
    ));
    env.options.set("mode", "fast").unwrap();
    assert!(!refresh_visibility(&mut env, None).unwrap());
    assert!(env.options.entries()[1].visible);
}

#[test]
fn frame_changes_refresh_once_after_return_unless_cancelled() {
    use std::cell::Cell;
    thread_local! {
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }
    unsafe extern "C" fn refresh() -> bool {
        CALLS.set(CALLS.get() + 1);
        false // No visible rows changed.
    }

    let mut env = environment(&[]);
    let mut definitions = [
        retro_variable {
            key: KEY.as_ptr(),
            value: c"Speed; slow|normal|fast".as_ptr(),
        },
        END,
    ];
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    let mut registration = retro_core_options_update_display_callback {
        callback: Some(refresh),
    };
    assert!(request!(
        env,
        RETRO_ENVIRONMENT_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK,
        registration
    ));
    let change = |value: &CStr| {
        let mut var = retro_variable {
            key: KEY.as_ptr(),
            value: value.as_ptr(),
        };
        // SAFETY: The descriptor and both strings live through this routed request.
        assert!(unsafe {
            callbacks::environment(RETRO_ENVIRONMENT_SET_VARIABLE, (&raw mut var).cast())
        });
    };
    callbacks::run(&mut env, None, || {
        change(c"normal");
        change(c"fast");
        assert_eq!(CALLS.get(), 0);
    })
    .unwrap();
    assert_eq!(CALLS.get(), 1);
    assert!(updated(&mut env));
    callbacks::run(&mut env, None, || change(c"fast")).unwrap();
    assert_eq!(CALLS.get(), 1);

    env.options.set("mode", "slow").unwrap();
    definitions[0].value = c"broken".as_ptr();
    assert!(!request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    callbacks::run(&mut env, None, || ()).unwrap();
    assert_eq!(CALLS.get(), 2);
    assert!(updated(&mut env));

    env.options.set("mode", "fast").unwrap();
    definitions[0].value = c"Speed; slow|fast".as_ptr();
    assert!(request!(env, RETRO_ENVIRONMENT_SET_VARIABLES, definitions));
    callbacks::run(&mut env, None, || ()).unwrap();
    assert_eq!(CALLS.get(), 2);
    assert!(!updated(&mut env));

    callbacks::run(&mut env, None, || {
        change(c"slow");
        // SAFETY: SHUTDOWN has no payload.
        assert!(unsafe { callbacks::environment(RETRO_ENVIRONMENT_SHUTDOWN, ptr::null_mut()) });
    })
    .unwrap();
    assert_eq!(CALLS.get(), 2);
}
