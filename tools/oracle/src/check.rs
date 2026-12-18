//! v1 policy: consume the entire observation stream, not an LCS or a raw golden file.
use super::{Frontend, Scenario};

const DIAGNOSTIC: &str = include_str!("../../../tests/compatibility/v1/diagnostic.frames");
const PULSE: &str = include_str!("../../../tests/compatibility/v1/pulse.frames");
const CALLBACKS: [&str; 5] = ["video", "sample", "batch", "poll", "input"];

#[derive(Default, Debug)]
pub struct Observations {
    pub metadata: usize,
    pub registrations: usize,
    pub probes: usize,
    pub serialized: bool,
}

struct Trace<'a> {
    scenario: Scenario,
    reference: bool,
    lines: std::iter::Peekable<std::iter::Enumerate<std::str::Lines<'a>>>,
    callbacks: [bool; 5],
    observed: Observations,
}

impl Trace<'_> {
    fn expect(&mut self, expected: &str) -> Result<(), String> {
        match self.lines.next() {
            Some((_, line)) if line == expected => Ok(()),
            Some((n, line)) => Err(format!(
                "line {}: expected `{expected}`, got `{line}`",
                n + 1
            )),
            None => Err(format!("trace ended before `{expected}`")),
        }
    }

    // Metadata is callable before environment setup. Both the order and the
    // multiplicity of setters vary; check coverage before the first retro_run.
    fn registrations(&mut self) -> Result<(), String> {
        while let Some(&(n, line)) = self.lines.peek() {
            if line == "metadata" {
                self.observed.metadata += 1;
            } else if let Some(name) = line.strip_prefix("register callback=") {
                let index = CALLBACKS
                    .iter()
                    .position(|s| *s == name)
                    .ok_or_else(|| format!("line {}: unknown callback {name}", n + 1))?;
                self.callbacks[index] = true;
                self.observed.registrations += 1;
            } else {
                break;
            }
            self.lines.next();
        }
        Ok(())
    }

    fn storage(&mut self, active: bool) -> Result<(), String> {
        if self.scenario.pulse() {
            return Ok(());
        }
        let value = if active { "first" } else { "none" };
        self.expect(&format!(
            "option key=diagnostic_mode accepted={active} value={value}"
        ))?;
        self.expect(&format!("update accepted={active} changed=false"))?;
        // The fixture interns by contents in first-seen order. In these fresh
        // homes system and save must be distinct and unchanged across queries.
        for (role, id) in [("system", "0"), ("save", "1")] {
            let value = if active { id } else { "null" };
            self.expect(&format!(
                "directory role={role} accepted={active} value={value}"
            ))?;
        }
        Ok(())
    }

    fn environment(&mut self, active: bool, nested: bool, no_game: bool) -> Result<(), String> {
        self.expect(if nested {
            "environment nested=true"
        } else {
            "environment"
        })?;
        if !self.scenario.pulse() {
            self.expect(&format!("scenario version=1 name={}", self.scenario.name()))?;
            self.expect(&format!(
                "define key=diagnostic_mode choices=first|second accepted={active}"
            ))?;
        }
        if self.scenario.pulse() || self.scenario.content().is_none() {
            self.expect(&format!("no_game requested=true accepted={no_game}"))?;
        }
        if !self.scenario.pulse() {
            self.expect(&format!("logging accepted={active}"))?;
        }
        self.storage(active)
    }

    // The pinned release makes paired probes. Validate their responses too:
    // never let a rejected active setup hide among incidental registrations.
    fn probes(&mut self, nested: bool) -> Result<(), String> {
        if self.reference {
            self.environment(false, nested, true)?;
            self.environment(false, nested, false)?;
            self.observed.probes += 2;
            self.registrations()?;
        }
        Ok(())
    }

    fn playback(&mut self) -> Result<(), String> {
        let frames = if self.scenario.pulse() {
            PULSE
        } else {
            DIAGNOSTIC
        };
        for expected in frames.lines() {
            if expected == "run frame=0" {
                self.registrations()?;
                self.probes(false)?;
                for (name, registered) in CALLBACKS.iter().zip(self.callbacks) {
                    if !registered {
                        return Err(format!("missing {name} registration before run"));
                    }
                }
            } else if expected.starts_with("set_av ") {
                self.registrations()?;
                self.probes(true)?;
            }
            self.expect(expected)?;
        }
        if self.reference && self.scenario == Scenario::Memory {
            self.expect("state_size bytes=4")?;
            while self
                .lines
                .peek()
                .is_some_and(|(_, line)| *line == "state_size bytes=4")
            {
                self.lines.next();
            }
            self.expect("serialize size=4 accepted=true frame=3")?;
            self.observed.serialized = true;
        }
        self.registrations()?;
        self.expect("unload")
    }

    fn session(mut self) -> Result<Observations, String> {
        self.registrations()?;
        self.probes(false)?;
        self.environment(true, false, true)?;
        self.registrations()?;
        if self.observed.metadata == 0 {
            return Err("no metadata query before init".into());
        }
        self.expect("init")?;
        self.storage(true)?;
        self.registrations()?;
        self.expect("load")?;
        if !self.scenario.pulse() {
            self.expect("performance level=2 accepted=true")?;
        }
        if self.scenario == Scenario::Reject {
            self.expect("content mode=none loaded=false")?;
        } else {
            self.expect("pixel requested=rgb565 accepted=true")?;
            let mode = match self.scenario {
                Scenario::Memory | Scenario::PulseMemory => "memory",
                Scenario::Path => "path",
                _ => "none",
            };
            self.expect(&format!("content mode={mode} loaded=true"))?;
            self.registrations()?;
            self.playback()?;
        }
        self.expect("deinit")?;
        self.storage(true)?;
        if let Some((n, line)) = self.lines.next() {
            return Err(format!("line {} after teardown: `{line}`", n + 1));
        }
        Ok(self.observed)
    }
}

/// Independently assert each side against the same behavioral contract plus
/// the reviewed exceptions for this release. Counts are for human review only.
pub fn check(scenario: Scenario, frontend: Frontend, events: &str) -> Result<Observations, String> {
    Trace {
        scenario,
        reference: frontend == Frontend::RetroArch,
        lines: events.lines().enumerate().peekable(),
        callbacks: [false; 5],
        observed: Observations::default(),
    }
    .session()
    .map_err(|error| format!("{} / {}: {error}", scenario.name(), frontend.name()))
}
