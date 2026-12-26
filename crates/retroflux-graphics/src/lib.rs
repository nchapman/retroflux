//! Opt-in device bindings for Retroflux renderers. Hosts own the device;
//! the emulator owns its rendering code and resources.

#[cfg(feature = "gl")]
pub mod gl;
#[cfg(all(feature = "gles", not(feature = "gl")))]
mod gl;
#[cfg(feature = "gles")]
pub mod gles;
#[cfg(feature = "vulkan")]
pub mod vulkan;

/// Best available evidence about the device executing renderer commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Acceleration {
    Hardware,
    Software,
    /// The driver did not provide enough information to tell.
    Unknown,
}

impl Acceleration {
    /// Classify a driver-reported renderer name. A graphics API or vendor
    /// name alone does not establish that rendering is hardware accelerated.
    pub fn from_renderer_name(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        if [
            "llvmpipe",
            "lavapipe",
            "softpipe",
            "swiftshader",
            "software rasterizer",
            "apple software renderer",
        ]
        .iter()
        .any(|id| name.contains(id))
        {
            return Self::Software;
        }
        let apple_silicon = name
            .strip_prefix("apple m")
            .is_some_and(|model| model.starts_with(|c: char| c.is_ascii_digit()));
        if apple_silicon
            || [
                "geforce",
                "quadro",
                "radeon",
                "adreno",
                "mali-",
                "powervr",
                "intel(r) graphics",
                "intel(r) hd",
                "intel(r) uhd",
                "intel(r) iris",
                "intel(r) arc",
                "intel iris",
                "intel hd graphics",
                "intel uhd graphics",
            ]
            .iter()
            .any(|id| name.contains(id))
        {
            return Self::Hardware;
        }
        Self::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::Acceleration;

    #[test]
    fn renderer_names_require_positive_evidence() {
        for name in [
            "LLVMpipe (LLVM 17)",
            "Mesa lavapipe",
            "softpipe",
            "ANGLE (GeForce, SwiftShader Device)",
        ] {
            assert_eq!(
                Acceleration::from_renderer_name(name),
                Acceleration::Software,
                "{name}"
            );
        }
        for name in [
            "Apple M2 Pro",
            "Mesa Intel(R) UHD Graphics",
            "AMD Radeon RX 6600",
            "NVIDIA GeForce RTX 3070",
            "Adreno (TM) 640",
            "Mali-G31",
        ] {
            assert_eq!(
                Acceleration::from_renderer_name(name),
                Acceleration::Hardware,
                "{name}"
            );
        }
        for name in ["", "Mesa", "Apple Metal", "ANGLE", "Unknown GPU"] {
            assert_eq!(
                Acceleration::from_renderer_name(name),
                Acceleration::Unknown,
                "{name}"
            );
        }
    }
}
