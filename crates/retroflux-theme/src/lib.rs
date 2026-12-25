//! Compile ES-DE themes into typed, merged views without loading any media.
//!
//! Compatibility target: ES-DE 0b2897d7d266607cf239138e0a374a4f69a814ed,
//! especially `es-core/src/ThemeData.cpp` (see `docs/emulationstation-themes.md`).
//! [`Theme`] caches XML from one trusted, **immutable** directory; reopen it to
//! see edits. Relative paths (even without `./`) are based at the XML file
//! that uses them. No home directory, working directory or ES-DE installation
//! resources are searched. Missing assets retain a confined path; `:/` engine
//! resources produce a diagnostic instead of a filesystem path.
//!
//! Compared with ES-DE we require a well-formed manifest, reject include cycles,
//! constrain file sizes, nesting and expansion, and reject non-finite numbers
//! and malformed hex colors. Variables use eager, single-pass substitution:
//! `${x}` in an assignment to `x` reads the *previous* value, not a recursion.
//! XML is UTF-8, at most 4 MiB per file and 32 files deep. One expanded value
//! may use up to 1 MiB. Each compile has a work budget covering all includes,
//! matched blocks, repeated names, substitutions and any override pass.
//!
//! [`Theme::capabilities`] exposes declarations and manifest diagnostics.
//! Empty or stale settings select the first entry (engine order for fonts,
//! declaration order for variants and palettes). Automatic aspect selection
//! includes ES-DE's implicit 16:9 candidate. [`Compiled::selection`] records
//! both the system variant and the gamelist variant after media overrides.
//! [`Compiled::transitions`] comes from the non-overridden pass. Fatal errors
//! include the XML file chain; each diagnostics list retains up to 1024 entries.

mod compiler;
mod manifest;
#[cfg(test)]
mod oracle;
mod schema;
mod xml;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub use manifest::{Animation, Capabilities, Choice, Profile, Selection, Variant};
use xml::Files;

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub variant: String,
    pub color_scheme: String,
    pub font_size: String,
    /// Supply the host locale here. Empty or `automatic` defaults to en_US.
    pub language: String,
    pub aspect_ratio: String,
    /// Empty or `automatic` follows the theme's transitions selection.
    pub transitions: String,
    /// None disables overrides. Otherwise supply the union of media kinds
    /// present anywhere in this system, including folders.
    pub available_media: Option<Vec<String>>,
    pub collection: Collection,
    /// Optional system.name if different from the `system` folder identifier.
    pub system_name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Collection {
    #[default]
    None,
    Auto,
    Custom,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub file: PathBuf,
    pub line: usize,
    pub level: Level,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    Debug,
    Warning,
    Error,
}

#[derive(Debug)]
pub struct Theme {
    files: Files,
    capabilities: Capabilities,
}

impl Theme {
    /// Read capabilities.xml once. Theme XML is loaded lazily per system.
    pub fn open(root: &Path) -> Result<Self> {
        let mut files = Files::new(root)?;
        let path = files.resolve(&files.root, "capabilities.xml")?;
        let manifest = files.read(&path, "themeCapabilities")?;
        let capabilities = Capabilities::parse(&manifest, &path);
        Ok(Self {
            files,
            capabilities,
        })
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Whether a custom collection can use a dedicated system theme.
    /// Use the same confined path resolution as compilation.
    pub fn has_system_theme(&self, name: &str) -> bool {
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\'])
            && self
                .files
                .resolve(&self.files.root, &format!("{name}/theme.xml"))
                .is_ok_and(|path| path.is_file())
    }

    /// `system` is a single theme folder name (also system.theme). `aspect`
    /// is width / height. A system XML file replaces, not augments, the root.
    pub fn compile(
        &mut self,
        system: &str,
        full_name: &str,
        settings: &Settings,
        aspect: f32,
    ) -> Result<Compiled> {
        compiler::compile(self, system, full_name, settings, aspect)
    }
}

#[derive(Clone, Debug)]
pub struct Compiled {
    views: HashMap<String, Vec<Element>>,
    pub selection: Selection,
    pub transitions: Profile,
    /// Per-system messages. Manifest diagnostics live on [`Capabilities`].
    pub diagnostics: Vec<Diagnostic>,
}

impl Compiled {
    /// Take the browser elements for display. ES-DE 0b2897d SystemView:815
    /// and GamelistView:399 supply a default primary when none was authored.
    /// Keep this policy out of the literal XML output returned by `view`.
    pub fn into_browser_view(mut self, systems: bool) -> Vec<Element> {
        let mut layers = self
            .views
            .remove(if systems { "system" } else { "gamelist" })
            .unwrap_or_default();
        if !layers.iter().any(|e| e.is_primary()) {
            layers.push(Element {
                kind: if systems { "carousel" } else { "textlist" }.into(),
                name: String::new(),
                properties: HashMap::new(),
            });
        }
        layers
    }

    /// `system`, `gamelist`, and `all` are separate. Order is ES-DE's
    /// lexicographic `type_name` map order, before any renderer z sorting.
    pub fn view(&self, name: &str) -> &[Element] {
        self.views.get(name).map_or(&[], Vec::as_slice)
    }
}

/// Keys of attributed properties are `badge_…`, `controller_…`, `button_…`,
/// or `icon_…`. Use [`Element::path`] for all asset keys, including staticImage.
#[derive(Clone, Debug)]
pub struct Element {
    pub kind: String,
    /// The XML name without ES-DE's internal type prefix.
    pub name: String,
    properties: HashMap<String, Value>,
}

#[derive(Clone, Debug)]
enum Value {
    String(String),
    Path(PathBuf),
    Pair([f32; 2]),
    Float(f32),
    Uint(u32),
    Color(u32),
    Bool(bool),
}

impl Element {
    pub fn is_primary(&self) -> bool {
        matches!(self.kind.as_str(), "carousel" | "grid" | "textlist")
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        match self.properties.get(key)? {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn path(&self, key: &str) -> Option<&Path> {
        match self.properties.get(key)? {
            Value::Path(p) => Some(p),
            _ => None,
        }
    }
    pub fn pair(&self, key: &str) -> Option<[f32; 2]> {
        match self.properties.get(key)? {
            Value::Pair(p) => Some(*p),
            _ => None,
        }
    }
    /// Reserved by ES-DE, but no property in the pinned schema is a rect.
    pub fn rect(&self, _key: &str) -> Option<[f32; 4]> {
        None
    }
    pub fn float(&self, key: &str) -> Option<f32> {
        match self.properties.get(key)? {
            Value::Float(n) => Some(*n),
            _ => None,
        }
    }
    pub fn uint(&self, key: &str) -> Option<u32> {
        match self.properties.get(key)? {
            Value::Uint(n) => Some(*n),
            _ => None,
        }
    }
    /// Packed 0xRRGGBBAA, opaque when the XML omits alpha.
    pub fn color(&self, key: &str) -> Option<u32> {
        match self.properties.get(key)? {
            Value::Color(n) => Some(*n),
            _ => None,
        }
    }
    pub fn boolean(&self, key: &str) -> Option<bool> {
        match self.properties.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}
