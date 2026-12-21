//! Cascade: ThemeData.cpp:659–818, 1830–2421. Each document, including one
//! reached inside a selector, runs its own full cascade before returning.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::{
    Capabilities, Collection, Compiled, Diagnostic, Element, Error, Level, Result, Selection,
    Settings, Theme, Value,
    manifest::has,
    schema::{self, Type},
    xml::{Files, Node, words},
};

pub(crate) fn compile(
    theme: &mut Theme,
    system: &str,
    full_name: &str,
    settings: &Settings,
    aspect: f32,
) -> Result<Compiled> {
    if system.len() > 4096
        || full_name.len() > 1 << 20
        || settings
            .system_name
            .as_ref()
            .is_some_and(|s| s.len() > 1 << 20)
    {
        return Err(Error("system variable length limit exceeded".into()));
    }
    if system.is_empty() || matches!(system, "." | "..") || system.contains(['/', '\\']) {
        return Err(Error(format!("invalid system folder {system:?}")));
    }
    if !aspect.is_finite() || aspect <= 0. {
        return Err(Error("aspect must be finite and positive".into()));
    }
    let files = &mut theme.files;
    let caps = &theme.capabilities;
    let local = files.resolve(&files.root, &format!("{system}/theme.xml"))?;
    let path = if local.exists() {
        local
    } else {
        files.resolve(&files.root, "theme.xml")?
    };
    let selection = caps.select(settings, aspect);
    let mut pass = Pass {
        files,
        caps,
        selection: &selection,
        variant: &selection.variant,
        variants: caps
            .variants
            .iter()
            .map(|v| v.choice.name.as_str())
            .collect(),
        schemes: caps.color_schemes.iter().map(|c| c.name.as_str()).collect(),
        profiles: caps
            .transitions
            .iter()
            .map(|p| p.choice.name.as_str())
            .collect(),
        variables: HashMap::new(),
        views: HashMap::new(),
        diagnostics: Vec::new(),
        stack: Vec::new(),
        transitions: None,
        remaining: 64 << 20,
        includes: 1024,
    };
    pass.system_variables(system, full_name, settings);
    pass.document(&path, true)?;
    let transitions = caps.profile(&settings.transitions, pass.transitions.as_deref());
    let mut views = std::mem::take(&mut pass.views);
    if selection.gamelist_variant != selection.variant {
        // Overrides may change variables or pull in a different include graph.
        // Re-evaluate in isolation; only replace the gamelist, not shared chrome.
        pass.variant = &selection.gamelist_variant;
        pass.variables.clear();
        pass.system_variables(system, full_name, settings);
        pass.document(&path, true)?;
        views.remove("gamelist");
        if let Some(view) = pass.views.remove("gamelist") {
            views.insert("gamelist".into(), view);
        }
    }
    Ok(Compiled {
        views: views
            .into_iter()
            .map(|(k, v)| (k, v.into_values().collect()))
            .collect(),
        transitions,
        diagnostics: pass.diagnostics,
        selection,
    })
}

struct Pass<'a> {
    files: &'a mut Files,
    caps: &'a Capabilities,
    selection: &'a Selection,
    variant: &'a str,
    variants: HashSet<&'a str>,
    schemes: HashSet<&'a str>,
    profiles: HashSet<&'a str>,
    variables: HashMap<String, String>,
    views: HashMap<String, BTreeMap<String, Element>>,
    diagnostics: Vec<Diagnostic>,
    stack: Vec<PathBuf>,
    transitions: Option<String>,
    remaining: usize,
    includes: usize,
}

impl Pass<'_> {
    // SystemData.cpp:1953–2036. Inapplicable properties are skipped only when
    // the *entire* resolved property consists of the backspace sentinel.
    fn system_variables(&mut self, system: &str, full_name: &str, settings: &Settings) {
        for (key, value) in [
            ("system.theme", system),
            (
                "system.name",
                settings.system_name.as_deref().unwrap_or(system),
            ),
            ("system.fullName", full_name),
        ] {
            self.variables.insert(key.into(), value.into());
            for (suffix, kind) in [
                ("noCollections", Collection::None),
                ("autoCollections", Collection::Auto),
                ("customCollections", Collection::Custom),
            ] {
                let value = if kind == settings.collection {
                    value
                } else {
                    "\x08"
                };
                self.variables
                    .insert(format!("{key}.{suffix}"), value.into());
            }
        }
    }

    // Charge before repeating work (including name list cross products and
    // repeated includes). A single value has a separate 1 MiB expansion cap.
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes + 64)
            .ok_or_else(|| Error("theme work limit exceeded".into()))?;
        Ok(())
    }

    fn expand(&mut self, mut input: &str) -> Result<String> {
        self.charge(input.len())?;
        let mut out = String::with_capacity(input.len().min(1 << 20));
        while let Some((prefix, tail)) = input.split_once("${") {
            let Some((name, rest)) = tail.split_once('}') else {
                break;
            };
            out.push_str(prefix);
            if let Some(value) = self.variables.get(name) {
                if out.len() + value.len() > 1 << 20 {
                    return Err(Error("variable expansion limit exceeded".into()));
                }
                out.push_str(value);
            }
            input = rest;
        }
        out.push_str(input);
        if out.len() > 1 << 20 {
            return Err(Error("variable expansion limit exceeded".into()));
        }
        self.charge(out.len())?;
        Ok(out)
    }

    fn document(&mut self, path: &Path, entry: bool) -> Result<()> {
        if self.stack.iter().any(|p| p == path) {
            return Err(Error(format!("include cycle at {}", path.display())));
        }
        if self.stack.len() >= 32 || self.includes == 0 {
            return Err(Error("include depth or count limit exceeded".into()));
        }
        self.includes -= 1;
        let node = self.files.read(path, "theme")?;
        self.stack.push(path.into());
        let result = self.block(&node, !entry);
        self.stack.pop();
        result.map_err(|e| Error(format!("{}: {e}", path.display())))
    }

    fn current(&self) -> &Path {
        self.stack.last().expect("inside theme document")
    }

    fn diagnostic(&mut self, node: &Node, level: Level, message: String) {
        if self.diagnostics.len() < 1024 {
            self.diagnostics.push(Diagnostic {
                file: self.current().into(),
                line: node.line,
                level,
                message,
            });
        }
    }

    fn block(&mut self, node: &Node, transitions: bool) -> Result<()> {
        self.charge(node.bytes)?;
        if let Some(legacy) = node
            .children
            .iter()
            .find(|c| matches!(c.tag.as_str(), "feature" | "formatVersion"))
        {
            return Err(Error(format!(
                "line {}: unsupported <{}>",
                legacy.line, legacy.tag
            )));
        }
        // loadFile omits parseTransitions at the entry root. Included files
        // and matching variant blocks do call it, before parsing variables.
        if transitions && let Some(profile) = node.child("transitions") {
            if !self.profiles.contains(profile.text.as_str()) {
                return Err(Error(format!(
                    "line {}: unknown transitions {:?}",
                    profile.line, profile.text
                )));
            }
            self.transitions = Some(profile.text.clone());
        }
        for group in node.named("variables") {
            for var in &group.children {
                let value = self.expand(&var.text)?;
                if !value.is_empty() {
                    self.variables.insert(var.tag.clone(), value);
                }
            }
        }
        let layout = matches!(node.tag.as_str(), "theme" | "variant" | "aspectRatio");
        if layout {
            for key in ["colorScheme", "fontSize", "language"] {
                self.selectors(node, key)?;
            }
        }
        for include in node.named("include") {
            self.include(include)
                .map_err(|e| Error(format!("line {} <include>: {e}", include.line)))?;
        }
        if layout {
            for view in node.named("view") {
                for name in names(view)? {
                    if !matches!(name, "system" | "gamelist" | "all") {
                        return Err(Error(format!(
                            "line {}: unsupported view {name:?}",
                            view.line
                        )));
                    }
                    self.charge(view.bytes)?;
                    self.view(name, view)?;
                }
            }
        }
        if node.tag == "theme" {
            self.selectors(node, "variant")?;
        }
        if matches!(node.tag.as_str(), "theme" | "variant") {
            self.selectors(node, "aspectRatio")?;
        }
        Ok(())
    }

    fn selectors(&mut self, node: &Node, tag: &str) -> Result<()> {
        let selected = match tag {
            "variant" => self.variant,
            "colorScheme" => &self.selection.color_scheme,
            "fontSize" => &self.selection.font_size,
            "language" => &self.selection.language,
            "aspectRatio" => &self.selection.aspect_ratio,
            _ => unreachable!(),
        };
        if selected.is_empty() {
            return Ok(());
        }
        for group in node.named(tag) {
            for name in names(group)? {
                let all = tag == "variant" && name == "all";
                let valid = match tag {
                    "variant" => all || self.variants.contains(name),
                    "colorScheme" => self.schemes.contains(name),
                    "fontSize" => has(&self.caps.font_sizes, name),
                    "language" => has(&self.caps.languages, name),
                    "aspectRatio" => has(&self.caps.aspect_ratios, name),
                    _ => unreachable!(),
                };
                if !valid {
                    return Err(Error(format!(
                        "line {}: <{tag}> {name:?} not defined in capabilities.xml",
                        group.line
                    )));
                }
                if all || name == selected {
                    self.block(group, tag == "variant")?;
                }
            }
        }
        Ok(())
    }

    fn include(&mut self, node: &Node) -> Result<()> {
        let value = self.expand(&node.text)?;
        let path = self
            .files
            .resolve(self.current().parent().unwrap(), &value)?;
        if value.is_empty() || !path.exists() {
            let message = format!("include {:?} not found ({})", node.text, path.display());
            if node.text == value {
                return Err(Error(message));
            }
            self.diagnostic(node, Level::Debug, message);
            return Ok(());
        }
        self.document(&path, false)
    }

    fn view(&mut self, view: &str, node: &Node) -> Result<()> {
        if !node.text.is_empty() {
            return Err(Error(format!(
                "line {}: unexpected text in <view>",
                node.line
            )));
        }
        for child in &node.children {
            let kind = &child.tag;
            if !child.text.is_empty() {
                return Err(Error(format!(
                    "line {}: unexpected text in <{kind}>",
                    child.line
                )));
            }
            let schema = schema::properties(kind)
                .ok_or_else(|| Error(format!("line {}: unknown element <{kind}>", child.line)))?;
            if child.attr("extra").is_some() {
                return Err(Error(format!(
                    "line {}: unsupported extra attribute on <{kind}>",
                    child.line
                )));
            }
            for name in names(child)? {
                if name.len() > 4096 {
                    return Err(Error("element name length limit exceeded".into()));
                }
                self.charge(child.bytes)?;
                let key = format!("{kind}_{name}");
                let mut values = Vec::new();
                for prop in &child.children {
                    if let Some(pair) =
                        self.property(kind, name, prop, schema(&prop.tag))
                            .map_err(|e| {
                                Error(format!(
                                    "line {}: {view}.{key}.{}: {e}",
                                    prop.line, prop.tag
                                ))
                            })?
                    {
                        values.push(pair);
                    }
                }
                let element = self
                    .views
                    .entry(view.into())
                    .or_default()
                    .entry(key)
                    .or_insert_with(|| Element {
                        kind: kind.clone(),
                        name: name.into(),
                        properties: HashMap::new(),
                    });
                element.properties.extend(values);
            }
        }
        Ok(())
    }

    fn property(
        &mut self,
        kind: &str,
        name: &str,
        node: &Node,
        ty: Option<Type>,
    ) -> Result<Option<(String, Value)>> {
        let ty = ty.ok_or_else(|| Error("unknown property".into()))?;
        let text = self.expand(&node.text)?;
        if text == "\x08" {
            return Ok(None);
        }
        if text.is_empty() {
            return Err(Error("blank property".into()));
        }
        let key = if let Some(attr) = schema::attribute(kind, &node.tag) {
            let value = node
                .attr(attr)
                .ok_or_else(|| Error(format!("missing {attr:?} attribute")))?;
            format!("{attr}_{value}")
        } else {
            node.tag.clone()
        };
        let value = match ty {
            Type::String => Value::String(text),
            Type::Bool => Value::Bool(text.starts_with(['1', 't', 'T', 'y', 'Y'])),
            Type::Uint => Value::Uint(integer(&text)),
            Type::Float => Value::Float(number(&text)?),
            Type::Pair => {
                let (x, y) = text
                    .split_once(' ')
                    .ok_or_else(|| Error(format!("invalid normalized pair {text:?}")))?;
                Value::Pair([number(x)?, number(y)?])
            }
            Type::Color => {
                if !matches!(text.len(), 6 | 8) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error(format!("invalid color {text:?}")));
                }
                let rgb = u32::from_str_radix(&text, 16).unwrap();
                Value::Color(if text.len() == 6 { rgb << 8 | 255 } else { rgb })
            }
            Type::Path => {
                let level = if text == node.text {
                    Level::Warning
                } else {
                    Level::Debug
                };
                if text.starts_with(':') {
                    self.diagnostic(
                        node,
                        level,
                        format!("{kind}_{name}.{key}: unavailable ES-DE resource {text:?}"),
                    );
                    return Ok(None);
                }
                let base = self.stack.last().unwrap().parent().unwrap();
                let (path, exists) = self.files.asset(base, &text)?;
                self.charge(path.as_os_str().len())?;
                if !exists {
                    self.diagnostic(
                        node,
                        level,
                        format!("{kind}_{name}.{key}: missing asset {}", path.display()),
                    );
                }
                Value::Path(path)
            }
        };
        Ok(Some((key, value)))
    }
}

fn names(node: &Node) -> Result<impl Iterator<Item = &str>> {
    node.attr("name").map(words).ok_or_else(|| {
        Error(format!(
            "line {}: <{}> missing name attribute",
            node.line, node.tag
        ))
    })
}

// strtoul(base 0): recognize hex and octal, stop at the first non-digit.
fn integer(text: &str) -> u32 {
    let text = text.trim_start();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (digits, base) = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (hex, 16)
    } else if digits.starts_with('0') {
        (digits, 8)
    } else {
        (digits, 10)
    };
    let n = digits
        .chars()
        .map_while(|c| c.to_digit(base))
        .fold(0u64, |n, d| {
            n.saturating_mul(base.into()).saturating_add(d.into())
        });
    if text.starts_with('-') && n != u64::MAX {
        n.wrapping_neg() as u32
    } else {
        n as u32
    }
}

// ES-DE uses atof/strtod, accepting numeric prefixes and defaulting to zero.
fn number(text: &str) -> Result<f32> {
    let s = text.trim_start();
    let mut rest = s.strip_prefix(['+', '-']).unwrap_or(s);
    if rest
        .get(..3)
        .is_some_and(|s| s.eq_ignore_ascii_case("inf") || s.eq_ignore_ascii_case("nan"))
    {
        return Err(Error("non-finite number".into()));
    }
    let digits = |c: char| c.is_ascii_digit();
    rest = rest.trim_start_matches(digits);
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(digits);
    }
    if let Some(exp) = rest.strip_prefix(['e', 'E']) {
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if exp.starts_with(digits) {
            rest = exp.trim_start_matches(digits);
        }
    }
    let n = s[..s.len() - rest.len()].parse::<f32>().unwrap_or(0.);
    if n.is_finite() {
        Ok(n)
    } else {
        Err(Error("non-finite number".into()))
    }
}
