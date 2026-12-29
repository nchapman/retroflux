use std::sync::Arc;

use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

pub(in crate::loader) fn validate(
    text: &str,
    capabilities: Capabilities,
) -> Result<(naga::Module, ModuleInfo), String> {
    validate_resources(text, capabilities, 1)
}

/// The extra linear sampler belongs only to our built-in coverage draw.
/// User-supplied text always goes through the single-texture entry point.
pub(in crate::loader) fn coverage() -> Result<(naga::Module, ModuleInfo), String> {
    use retroflux_video::frame_shader;
    validate_resources(
        &frame_shader::source(frame_shader::COVERAGE),
        Capabilities::empty(),
        2,
    )
}

fn validate_resources(
    text: &str,
    capabilities: Capabilities,
    bindings: usize,
) -> Result<(naga::Module, ModuleInfo), String> {
    let module = naga::front::wgsl::parse_str(text).map_err(|e| e.emit_to_string(text))?;
    // Naga validates per entry point, so
    // even an alias of binding zero can pass if the effect ignores `pixels`.
    if module
        .global_variables
        .iter()
        .filter(|(_, var)| var.binding.is_some())
        .count()
        != bindings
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

/// Stock coverage is optional, but resource failures and device loss are
/// not shader rejections. Never retry those through a different draw.
pub(in crate::loader) fn optional_coverage<T>(
    result: Result<T, Error>,
) -> Result<Option<T>, Error> {
    match result {
        Ok(pipeline) => Ok(Some(pipeline)),
        Err(Error::Rejected(error)) => {
            retroflux_core::log!("Hardware video: {error}; using nearest scaling");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[test]
fn only_rejected_coverage_falls_back_to_nearest() {
    assert_eq!(optional_coverage(Ok(42)).unwrap(), Some(42));
    assert_eq!(
        optional_coverage::<()>(Err(Error::Rejected("invalid".into()))).unwrap(),
        None
    );
    assert!(matches!(
        optional_coverage::<()>(Err(Error::Device("lost".into()))),
        Err(Error::Device(_))
    ));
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
            retroflux_core::log!("Hardware video: {error}; disabling screen effects");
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
