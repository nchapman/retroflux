use std::sync::Arc;

use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

pub(in crate::loader) fn validate(
    text: &str,
    capabilities: Capabilities,
) -> Result<(naga::Module, ModuleInfo), String> {
    let module = naga::front::wgsl::parse_str(text).map_err(|e| e.emit_to_string(text))?;
    // Both backends supply only `pixels`. Validation is per entry point, so
    // even an alias of binding zero can pass if the effect ignores `pixels`.
    if module
        .global_variables
        .iter()
        .filter(|(_, var)| var.binding.is_some())
        .count()
        != 1
    {
        return Err("Frame effects cannot declare additional resources".into());
    }
    let info = Validator::new(ValidationFlags::all(), capabilities)
        .validate(&module)
        .map_err(|e| e.emit_to_string(text))?;
    Ok((module, info))
}

#[derive(Debug, thiserror::Error)]
pub(in crate::loader) enum Error {
    #[error("{0}")]
    Rejected(String),
    #[error("{0}")]
    Device(String),
}

impl Error {
    pub(in crate::loader) fn pass(self, index: usize) -> Self {
        let message = format!("shader pass {}: {self}", index + 1);
        match self {
            Self::Rejected(_) => Self::Rejected(message),
            Self::Device(_) => Self::Device(message),
        }
    }
}

// Like RetroArch 69a4f0e (gl3.c:2640, vulkan.c:3973), replace a rejected
// chain with stock. Retry only pipeline setup, never the guest or submission.
pub(in crate::loader) fn install<T>(
    effects: &Arc<[String]>,
    mut build: impl FnMut(&Arc<[String]>) -> Result<T, Error>,
) -> Result<(T, bool), String> {
    match build(effects) {
        Ok(value) => Ok((value, false)),
        Err(Error::Rejected(error)) if !effects.is_empty() => {
            eprintln!("Hardware video: {error}; disabling screen effects");
            build(&Arc::default())
                .map(|value| (value, true))
                .map_err(|e| e.to_string())
        }
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn only_rejected_optional_effects_fall_back_once() {
    let requested = Arc::from(["bad".into()]);
    let mut attempts = Vec::new();
    let result = install(&requested, |chain| {
        attempts.push(chain.len());
        if chain.is_empty() {
            Ok(())
        } else {
            Err(Error::Rejected("invalid".into()))
        }
    });
    assert_eq!(result, Ok(((), true)));
    assert_eq!(attempts, [1, 0]);
    let device = install(&requested, |chain| {
        assert!(!chain.is_empty());
        Err::<(), _>(Error::Device("lost".into()).pass(1))
    });
    assert_eq!(device.unwrap_err(), "shader pass 2: lost");
    let stock = install(&requested, |chain| {
        Err::<(), _>(Error::Rejected(format!("failed {}", chain.len())))
    });
    assert_eq!(stock.unwrap_err(), "failed 0");
}
