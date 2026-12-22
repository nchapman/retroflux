//! Diagnostic option registrations, separate from the observation scenarios.
use std::ffi::CStr;
use std::ptr;

use super::abi::*;
use super::{Core, trace};

const KEY: &CStr = c"diagnostic_mode";
const EMPTY: OptionValues = [OptionValue {
    value: ptr::null(),
    label: ptr::null(),
}; 128];

fn values() -> OptionValues {
    let mut values = EMPTY;
    values[0] = OptionValue {
        value: c"first".as_ptr(),
        label: c"First".as_ptr(),
    };
    values[1] = OptionValue {
        value: c"second".as_ptr(),
        label: c"Second".as_ptr(),
    };
    values
}

impl Core {
    pub(super) fn testing_options(&self) -> bool {
        matches!(
            self.scenario.as_str(),
            "diff"
                | "diff-channels"
                | "four-pads"
                | "diff-null"
                | "diff-missing"
                | "options-legacy"
                | "options-v1"
                | "options-v2"
                | "options-change"
                | "save-resize"
                | "save-bad-unload"
        )
    }

    pub(super) fn register_options(&self) {
        match self.scenario.as_str() {
            "options-v1" => self.register_v1(),
            "options-v2" | "options-change" => self.register_v2(),
            _ => self.register_legacy(),
        }
        self.check_option(Some("registration"));
    }

    fn register_legacy(&self) {
        let mut definition = *b"Mode; first|second\0";
        let mut options = [
            Variable {
                key: KEY.as_ptr(),
                value: definition.as_ptr().cast(),
            },
            Variable {
                key: ptr::null(),
                value: ptr::null(),
            },
        ];
        assert!(self.request(SET_VARIABLES, &mut options));
        definition.fill(0);
    }

    fn register_v1(&self) {
        let mut definitions = [
            OptionDefinition {
                key: KEY.as_ptr(),
                desc: c"Mode".as_ptr(),
                info: c"Select the diagnostic mode.".as_ptr(),
                values: values(),
                default_value: c"second".as_ptr(),
            },
            OptionDefinition {
                key: ptr::null(),
                desc: ptr::null(),
                info: ptr::null(),
                values: EMPTY,
                default_value: ptr::null(),
            },
        ];
        assert!(self.request(SET_CORE_OPTIONS, &mut definitions));
    }

    fn register_v2(&self) {
        let mut categories = [
            OptionCategory {
                key: c"video".as_ptr(),
                desc: c"Video".as_ptr(),
                info: c"Video settings.".as_ptr(),
            },
            OptionCategory::default(),
        ];
        let mut definitions = [
            OptionDefinitionV2 {
                key: KEY.as_ptr(),
                desc: c"Video Mode".as_ptr(),
                desc_categorized: c"Mode".as_ptr(),
                info: c"Select the diagnostic video mode.".as_ptr(),
                info_categorized: c"Select the diagnostic mode.".as_ptr(),
                category_key: categories[0].key,
                values: values(),
                default_value: c"second".as_ptr(),
            },
            OptionDefinitionV2 {
                key: ptr::null(),
                desc: ptr::null(),
                desc_categorized: ptr::null(),
                info: ptr::null(),
                info_categorized: ptr::null(),
                category_key: ptr::null(),
                values: EMPTY,
                default_value: ptr::null(),
            },
        ];
        let mut options = OptionsV2 {
            categories: categories.as_mut_ptr(),
            definitions: definitions.as_mut_ptr(),
        };
        // The return value reports category support, not registration success.
        self.request(SET_CORE_OPTIONS_V2, &mut options);
    }

    fn check_update(&self, expected: bool) {
        let mut updated = !expected;
        assert!(self.request(GET_VARIABLE_UPDATE, &mut updated));
        assert_eq!(updated, expected);
    }

    pub(super) fn check_option(&self, stage: Option<&str>) -> bool {
        let mut variable = Variable {
            key: KEY.as_ptr(),
            value: ptr::null(),
        };
        assert!(self.request(GET_VARIABLE, &mut variable));
        assert!(!variable.value.is_null());
        // SAFETY: A successful lookup returns a readable frontend-owned C string.
        let mode = unsafe { CStr::from_ptr(variable.value) };
        let first = mode == c"first";
        if self.testing_options() {
            assert!(first || mode == c"second");
            if let Some(stage) = stage {
                trace(&format!("{stage} mode={}", mode.to_str().unwrap()));
            }
        } else {
            assert_eq!(mode, c"first");
        }
        self.check_update(false);
        first
    }

    pub(super) fn step_options(&self) {
        let already_first = self.check_option(Some("step"));
        if self.scenario == "options-change" {
            let mut variable = Variable {
                key: KEY.as_ptr(),
                value: c"first".as_ptr(),
            };
            assert!(self.request(SET_VARIABLE, &mut variable));
            if !already_first {
                // Only GET_VARIABLE consumes the notification, not polling it.
                self.check_update(true);
                self.check_update(true);
            }
            assert!(self.check_option(Some("changed")));
        }
    }
}
