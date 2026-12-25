//! Raw declarations for dynamically loaded libretro cores.
//!
//! Generated from the vendored public header by `mise run bindings:generate`.
//! `mise run bindings:check` compares the declarations and native C layouts.
//! The `Exports` table is Rust-side only; it is never passed across the ABI.

#[allow(non_camel_case_types)]
mod bindings;

pub use bindings::*;

#[cfg(feature = "vulkan")]
pub mod vulkan;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_alias_uses_current_name() {
        assert_eq!(
            environment_name(RETRO_ENVIRONMENT_GET_CONTENT_DIRECTORY),
            Some("GET_CORE_ASSETS_DIRECTORY")
        );
    }

    #[test]
    fn experimental_bit_distinguishes_commands() {
        assert_eq!(
            environment_name(RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS),
            Some("SET_SERIALIZATION_QUIRKS")
        );
        assert_eq!(
            environment_name(RETRO_ENVIRONMENT_SET_HW_SHARED_CONTEXT),
            Some("SET_HW_SHARED_CONTEXT")
        );
    }

    #[test]
    fn unknown_commands_have_no_name() {
        assert_eq!(environment_name(u32::MAX), None);
        assert_eq!(
            environment_name(RETRO_ENVIRONMENT_PRIVATE | RETRO_ENVIRONMENT_SHUTDOWN),
            None
        );
    }
}
