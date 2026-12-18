//! Opt-in, read-only diagnostics for a loaded configuration. This is not a
//! save-state format. Never advance a device or issue a bus read to answer a
//! query. Use `Unavailable` if a safe sample isn't possible at this boundary.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::CoreError;

pub const SCHEMA: &str = "retroflux.inspection.v1";

/// Features advertised by this build for this component, not requirements
/// imposed on other machines. Absence means *not advertised*.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// Read-only diagnostic fields, independent of save-state support.
    State,
    Peek,
    Mapping,
    Bus,
    Hardware,
    Coverage,
    Instructions,
    Disassembly,
    WriteOutcomes,
    Mutations,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub name: String,
    /// Clock used for sample timestamps, if any.
    pub clock: Option<String>,
    pub features: Vec<Feature>,
}

/// Rate at the sampled boundary. A rate change does not rescale history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub name: String,
    pub ticks: u64,
    pub hz_numerator: u64,
    pub hz_denominator: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Fixed,
    Emulated,
    Seeded,
    Recorded,
    Host,
    Unknown,
}

/// Describes an external influence, not the private seed, input or epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalInput {
    pub name: String,
    pub source: Source,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub components: Vec<Component>,
    pub clocks: Vec<Clock>,
    pub inputs: Vec<ExternalInput>,
}

/// Keep signedness and the full 64-bit range across JSON round trips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    Unsigned(u64),
    Signed(i64),
    Flag(bool),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sample {
    /// Current at the declared boundary, without changing the machine.
    Current {
        fields: Vec<Field>,
    },
    /// Lazy device: only valid through this tick on its declared clock.
    Materialized {
        through: u64,
        fields: Vec<Field>,
    },
    Unavailable {
        reason: String,
    },
}

/// No dependence on the execution loop, device ownership or snapshot layout.
pub trait InspectState {
    fn capabilities(&self) -> Capabilities;
    fn inspect(&self, component: &str) -> Result<Sample, CoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub component: String,
    pub sample: Sample,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub schema: String,
    pub core: String,
    pub version: String,
    /// Caller-supplied replay identity: include build, content, resolved
    /// settings, input and initial conditions. Never use a private path.
    pub domain: String,
    /// Producer-supplied replay position. Zero is load; count successful
    /// steps monotonically across resets, including any restored prefix.
    pub frame: u64,
    pub capabilities: Capabilities,
    pub readings: Vec<Reading>,
}

fn label(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && !value.trim().is_empty()
        && !value.chars().any(char::is_control)
}
pub(super) fn names<'a>(items: impl Iterator<Item = &'a str>) -> Result<(), CoreError> {
    let mut seen = BTreeSet::new();
    for name in items {
        if !label(name) || !seen.insert(name) || seen.len() > 128 {
            return Err("invalid, duplicate or excessive inspection labels".into());
        }
    }
    Ok(())
}
impl Capabilities {
    pub(super) fn readable(&self, name: &str) -> Result<&Component, CoreError> {
        self.components
            .iter()
            .find(|c| c.name == name && c.features.contains(&Feature::State))
            .ok_or_else(|| "component does not advertise state inspection".into())
    }
    pub fn validate(&self) -> Result<(), CoreError> {
        names(self.components.iter().map(|c| c.name.as_str()))?;
        names(self.inputs.iter().map(|i| i.name.as_str()))?;
        names(self.clocks.iter().map(|c| c.name.as_str()))?;
        if self
            .clocks
            .iter()
            .any(|c| c.hz_numerator == 0 || c.hz_denominator == 0)
        {
            return Err("invalid clock rate".into());
        }
        for c in &self.components {
            if c.clock
                .as_ref()
                .is_some_and(|name| !self.clocks.iter().any(|clock| &clock.name == name))
            {
                return Err("unknown component clock".into());
            }
            if c.features.iter().collect::<BTreeSet<_>>().len() != c.features.len() {
                return Err("duplicate component feature".into());
            }
        }
        Ok(())
    }
}
impl Report {
    /// Validate declarations and samples, including reports read from disk.
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.schema != SCHEMA
            || !label(&self.core)
            || !label(&self.version)
            || !label(&self.domain)
        {
            return Err("invalid inspection identity".into());
        }
        self.capabilities.validate()?;
        names(self.readings.iter().map(|r| r.component.as_str()))?;
        for reading in &self.readings {
            let component = self.capabilities.readable(&reading.component)?;
            let fields =
                match &reading.sample {
                    Sample::Unavailable { reason } => {
                        if !label(reason) {
                            return Err("missing or invalid unavailability reason".into());
                        }
                        continue;
                    }
                    Sample::Current { fields } => fields,
                    Sample::Materialized { through, fields } => {
                        if !self.capabilities.clocks.iter().any(|c| {
                            Some(&c.name) == component.clock.as_ref() && *through <= c.ticks
                        }) {
                            return Err("materialized sample needs a valid clock and tick".into());
                        }
                        fields
                    }
                };
            names(fields.iter().map(|f| f.name.as_str()))?;
            if fields.is_empty()
                || fields
                    .iter()
                    .any(|f| matches!(&f.value, Value::Text(s) if s.len()>256))
            {
                return Err("empty sample or oversized inspection text".into());
            }
        }
        Ok(())
    }
}
