//! The parameter registry: canonical parameters, per-type templates, KiCad export mapping
//! and distributor aliases. Lives in the library repo under `registry/` as TOML.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::units::{self, Unit};
use crate::{Error, Result, fsutil};

pub const REGISTRY_FILES: &[(&str, &str)] = &[
    ("parameters.toml", include_str!("../registry-defaults/parameters.toml")),
    ("part-types.toml", include_str!("../registry-defaults/part-types.toml")),
    ("kicad-export.toml", include_str!("../registry-defaults/kicad-export.toml")),
    ("aliases.toml", include_str!("../registry-defaults/aliases.toml")),
];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ParamKind {
    Number,
    Int,
    Text,
    Enum,
    Bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    pub label: String,
    #[serde(rename = "type")]
    pub kind: ParamKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Display symbol of `unit`, filled in after loading (for the UI).
    #[serde(default, skip_deserializing)]
    pub unit_symbol: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartType {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub description: String,
    /// param -> (other param -> required value)
    #[serde(default)]
    pub only_if: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub exclude_from_bom: bool,
    #[serde(default)]
    pub exclude_from_board: bool,
    #[serde(default)]
    pub exclude_from_sim: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportField {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub visible: bool,
    #[serde(default = "yes")]
    pub export: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportConfig {
    #[serde(default = "yes")]
    pub export_unlisted: bool,
    #[serde(default)]
    pub fields: BTreeMap<String, ExportField>,
}

/// A parameter value as stored in a part file (base units for numbers).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Int(i64),
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct Registry {
    pub params: BTreeMap<String, ParamDef>,
    pub common: PartType,
    pub types: BTreeMap<String, PartType>,
    pub export: ExportConfig,
    pub aliases: BTreeMap<String, String>,
    /// True when the repo has no registry files and the built-in defaults are in use.
    pub using_defaults: bool,
    /// Problems found in the registry files themselves.
    pub problems: Vec<String>,
}

impl Default for Registry {
    fn default() -> Self {
        Registry::defaults()
    }
}

fn parse_toml<T: serde::de::DeserializeOwned>(name: &str, text: &str) -> Result<T> {
    toml::from_str(text).map_err(|e| Error::Invalid(format!("registry/{name}: {e}")))
}

impl Registry {
    pub fn dir(repo_root: &Path) -> std::path::PathBuf {
        repo_root.join("registry")
    }

    /// Load from the repo; falls back to the built-in defaults when files are missing.
    pub fn load(repo_root: &Path) -> Registry {
        let dir = Self::dir(repo_root);
        let mut missing = false;
        let texts: Vec<String> = REGISTRY_FILES
            .iter()
            .map(|(name, default)| match fsutil::read(&dir.join(name)) {
                Ok(t) => t,
                Err(_) => {
                    missing = true;
                    default.to_string()
                }
            })
            .collect();
        match Self::from_texts(&texts) {
            Ok(mut r) => {
                r.using_defaults = missing;
                if missing {
                    r.problems.push("registry files are missing from the library; using the built-in defaults".into());
                }
                r
            }
            Err(e) => {
                let mut r = Self::defaults();
                r.problems.push(format!("{e}; using the built-in defaults until it is fixed"));
                r
            }
        }
    }

    pub fn defaults() -> Registry {
        let texts: Vec<String> = REGISTRY_FILES.iter().map(|(_, t)| t.to_string()).collect();
        let mut r = Self::from_texts(&texts).expect("built-in registry is valid");
        r.using_defaults = true;
        r
    }

    fn from_texts(texts: &[String]) -> Result<Registry> {
        let mut params: BTreeMap<String, ParamDef> = parse_toml("parameters.toml", &texts[0])?;
        let mut types: BTreeMap<String, PartType> = parse_toml("part-types.toml", &texts[1])?;
        let export: ExportConfig = parse_toml("kicad-export.toml", &texts[2])?;
        let aliases: BTreeMap<String, String> = parse_toml("aliases.toml", &texts[3])?;
        let common = types.remove("common").unwrap_or_default();
        for def in params.values_mut() {
            def.unit_symbol = def.unit.as_deref().and_then(units::unit).map(|u| u.symbol.to_string());
        }
        let aliases = aliases.into_iter().map(|(k, v)| (k.to_lowercase(), v)).collect();
        let mut r = Registry { params, common, types, export, aliases, using_defaults: false, problems: Vec::new() };
        r.problems = r.validate();
        Ok(r)
    }

    /// Write the default registry files into a repo (only the ones that are missing).
    pub fn write_defaults(repo_root: &Path) -> Result<Vec<std::path::PathBuf>> {
        let dir = Self::dir(repo_root);
        let mut written = Vec::new();
        for (name, text) in REGISTRY_FILES {
            let path = dir.join(name);
            if !path.exists() {
                fsutil::write_atomic(&path, text)?;
                written.push(path);
            }
        }
        let keep = dir.join(".gitkeep");
        if keep.exists() && !written.is_empty() {
            std::fs::remove_file(&keep).map_err(Error::io(&keep))?;
            written.push(keep);
        }
        Ok(written)
    }

    fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, def) in &self.params {
            if def.kind == ParamKind::Enum && def.values.is_empty() {
                out.push(format!("parameter {name} is an enum without values"));
            }
            match (&def.unit, def.kind) {
                (Some(u), _) if units::unit(u).is_none() => out.push(format!("parameter {name} has unknown unit {u}")),
                (Some(_), k) if k != ParamKind::Number => {
                    out.push(format!("parameter {name} has a unit but is not a number"))
                }
                _ => {}
            }
        }
        for (tname, t) in
            std::iter::once(("common", &self.common)).chain(self.types.iter().map(|(k, v)| (k.as_str(), v)))
        {
            for p in &t.params {
                if !self.params.contains_key(p) {
                    out.push(format!("part type {tname} uses unknown parameter {p}"));
                }
            }
            for p in &t.required {
                if !t.params.contains(p) {
                    out.push(format!("part type {tname} requires {p}, which is not in its params"));
                }
            }
            for (p, cond) in &t.only_if {
                if !t.params.contains(p) {
                    out.push(format!("part type {tname}: only_if for {p}, which is not in its params"));
                }
                for k in cond.keys() {
                    if !self.params.contains_key(k) {
                        out.push(format!("part type {tname}: only_if refers to unknown parameter {k}"));
                    }
                }
            }
            for template in [&t.value, &t.description] {
                for (name, _) in placeholders(template) {
                    if !self.params.contains_key(name) && name != "mpn" && name != "manufacturer" {
                        out.push(format!("part type {tname}: template uses unknown placeholder {{{name}}}"));
                    }
                }
            }
        }
        for (alias, target) in &self.aliases {
            if !self.params.contains_key(target) {
                out.push(format!("alias {alias:?} points to unknown parameter {target}"));
            }
        }
        out
    }

    /// Parameters that apply to a part type: common ones first, then the type's own.
    pub fn type_params(&self, part_type: &str) -> Vec<&str> {
        let mut out: Vec<&str> = self.common.params.iter().map(String::as_str).collect();
        if let Some(t) = self.types.get(part_type) {
            for p in &t.params {
                if !out.contains(&p.as_str()) {
                    out.push(p);
                }
            }
        }
        out
    }

    pub fn is_required(&self, part_type: &str, param: &str) -> bool {
        self.common.required.iter().any(|r| r == param)
            || self.types.get(part_type).is_some_and(|t| t.required.iter().any(|r| r == param))
    }

    /// Whether a conditional parameter applies given the part's other values.
    pub fn applies(&self, part_type: &str, param: &str, values: &BTreeMap<String, ParamValue>) -> bool {
        let Some(cond) = self.types.get(part_type).and_then(|t| t.only_if.get(param)) else { return true };
        cond.iter().all(|(k, want)| matches!(values.get(k), Some(ParamValue::Text(v)) if v == want))
    }

    fn unit_of(&self, param: &str) -> Option<&'static Unit> {
        self.params.get(param).and_then(|d| d.unit.as_deref()).and_then(units::unit)
    }

    /// Parse what a person typed into a stored value.
    pub fn parse_input(&self, param: &str, input: &str) -> std::result::Result<ParamValue, String> {
        let def = self.params.get(param).ok_or_else(|| format!("unknown parameter {param}"))?;
        let s = input.trim();
        match def.kind {
            ParamKind::Number => match self.unit_of(param) {
                Some(u) => units::parse(s, u).map(ParamValue::Number),
                None => s.parse::<f64>().map(ParamValue::Number).map_err(|_| format!("{s:?} is not a number")),
            },
            ParamKind::Int => s.parse::<i64>().map(ParamValue::Int).map_err(|_| format!("{s:?} is not a whole number")),
            ParamKind::Bool => match s.to_lowercase().as_str() {
                "true" | "yes" | "y" | "1" => Ok(ParamValue::Bool(true)),
                "false" | "no" | "n" | "0" => Ok(ParamValue::Bool(false)),
                _ => Err(format!("{s:?} is not yes/no")),
            },
            ParamKind::Enum => def
                .values
                .iter()
                .find(|v| v.eq_ignore_ascii_case(s))
                .map(|v| ParamValue::Text(v.clone()))
                .ok_or_else(|| format!("{s:?} is not one of: {}", def.values.join(", "))),
            ParamKind::Text => Ok(ParamValue::Text(s.to_string())),
        }
    }

    /// Check a value read from a file; returns the value coerced to the parameter's type.
    pub fn check_value(&self, param: &str, v: &ParamValue) -> std::result::Result<ParamValue, String> {
        let def = self.params.get(param).ok_or_else(|| format!("unknown parameter {param}"))?;
        match (def.kind, v) {
            (ParamKind::Number, ParamValue::Number(_)) => Ok(v.clone()),
            (ParamKind::Number, ParamValue::Int(i)) => Ok(ParamValue::Number(*i as f64)),
            (ParamKind::Int, ParamValue::Int(_)) | (ParamKind::Bool, ParamValue::Bool(_)) => Ok(v.clone()),
            (ParamKind::Int, ParamValue::Number(f)) if f.fract() == 0.0 => Ok(ParamValue::Int(*f as i64)),
            (ParamKind::Text, ParamValue::Text(_)) => Ok(v.clone()),
            (ParamKind::Enum, ParamValue::Text(s)) => match def.values.iter().find(|x| *x == s) {
                Some(_) => Ok(v.clone()),
                None => Err(format!("{s:?} is not one of: {}", def.values.join(", "))),
            },
            (_, ParamValue::Text(s)) => match self.parse_input(param, s) {
                Ok(parsed) => Err(format!("stored as text {s:?}; should be {}", self.storage_repr(&parsed))),
                Err(e) => Err(e),
            },
            (k, other) => Err(format!("{other:?} does not fit a {k:?} parameter")),
        }
    }

    fn storage_repr(&self, v: &ParamValue) -> String {
        match v {
            ParamValue::Number(n) => format!("{n}"),
            ParamValue::Int(i) => i.to_string(),
            ParamValue::Bool(b) => b.to_string(),
            ParamValue::Text(t) => format!("{t:?}"),
        }
    }

    /// Display text for a stored value ("10kΩ"; `with_unit = false` gives "10k").
    pub fn format(&self, param: &str, v: &ParamValue, with_unit: bool) -> String {
        match v {
            ParamValue::Number(n) => units::format(*n, self.unit_of(param), with_unit),
            ParamValue::Int(i) => i.to_string(),
            ParamValue::Bool(b) => (if *b { "yes" } else { "no" }).to_string(),
            ParamValue::Text(t) => t.clone(),
        }
    }

    /// Text that parses back to exactly the stored value (for pre-filling editors).
    pub fn format_input(&self, param: &str, v: &ParamValue) -> String {
        match v {
            ParamValue::Number(n) => units::format_exact(*n, self.unit_of(param), true),
            other => self.format(param, other, true),
        }
    }

    /// The canonical parameter for a name: the name itself, or an alias.
    pub fn canonical(&self, name: &str) -> Option<&str> {
        if let Some((k, _)) = self.params.get_key_value(name) {
            return Some(k);
        }
        self.aliases.get(&name.to_lowercase()).map(String::as_str)
    }

    /// A likely canonical name for an unknown one (alias, same letters, or a near miss).
    pub fn suggest(&self, name: &str) -> Option<String> {
        if let Some(c) = self.canonical(name) {
            return Some(c.to_string());
        }
        let norm = |s: &str| s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
        let n = norm(name);
        self.params
            .iter()
            .map(|(k, d)| (k, levenshtein(&n, &norm(k)).min(levenshtein(&n, &norm(&d.label)))))
            .filter(|(_, dist)| *dist <= 2.max(n.len() / 5))
            .min_by_key(|(_, d)| *d)
            .map(|(k, _)| k.clone())
    }
}

/// `{name}` and `{name:bare}` placeholders in a template, as (name, bare).
pub fn placeholders(template: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        let inner = &rest[start + 1..start + len];
        let (name, bare) = match inner.split_once(':') {
            Some((n, "bare")) => (n, true),
            _ => (inner, false),
        };
        out.push((name.trim(), bare));
        rest = &rest[start + len + 1..];
    }
    out
}

/// Fill a template. `lookup(name, bare)` returns the text for a placeholder, or None.
/// Placeholders without a value vanish, along with the extra whitespace they leave.
/// A literal suffix glued to an empty placeholder (e.g. the "P" in "{positions}P") goes too.
pub fn render(template: &str, lookup: impl Fn(&str, bool) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    let mut dropped = false;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        let lit = &rest[..start];
        out.push_str(if dropped { lit.trim_start_matches(|c: char| !c.is_whitespace()) } else { lit });
        let inner = &rest[start + 1..start + len];
        let (name, bare) = match inner.split_once(':') {
            Some((n, "bare")) => (n, true),
            _ => (inner, false),
        };
        match lookup(name.trim(), bare).filter(|s| !s.is_empty()) {
            Some(v) => {
                out.push_str(&v);
                dropped = false;
            }
            None => dropped = true,
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(if dropped { rest.trim_start_matches(|c: char| !c.is_whitespace()) } else { rest });
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != *cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let r = Registry::defaults();
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        assert_eq!(r.types.len(), 5);
        assert_eq!(r.type_params("resistor")[..3], ["package", "mounting", "temp_range"]);
        assert!(r.is_required("resistor", "package") && r.is_required("resistor", "resistance"));
        assert!(!r.is_required("resistor", "tempco"));
        assert_eq!(r.params["resistance"].unit_symbol.as_deref(), Some("Ω"));
    }

    #[test]
    fn parse_and_format_params() {
        let r = Registry::defaults();
        assert_eq!(r.parse_input("resistance", "4k7"), Ok(ParamValue::Number(4700.0)));
        assert_eq!(r.parse_input("dielectric", "x7r"), Ok(ParamValue::Text("X7R".into())));
        assert!(r.parse_input("dielectric", "X9Z").is_err());
        assert_eq!(r.parse_input("positions", "8"), Ok(ParamValue::Int(8)));
        assert_eq!(r.parse_input("shielded", "yes"), Ok(ParamValue::Bool(true)));
        assert_eq!(r.format("capacitance", &ParamValue::Number(1e-7), true), "100nF");
        assert_eq!(r.format("pitch", &ParamValue::Number(0.00254), true), "2.54mm");
        assert_eq!(r.check_value("resistance", &ParamValue::Int(10)), Ok(ParamValue::Number(10.0)));
        assert!(r.check_value("resistance", &ParamValue::Text("10k".into())).unwrap_err().contains("should be 10000"));
    }

    #[test]
    fn templates_drop_missing_values() {
        let vals = |name: &str, _bare: bool| match name {
            "positions" => None,
            "series" => Some("PH".to_string()),
            "pitch" => Some("2mm".to_string()),
            _ => None,
        };
        assert_eq!(render("CONN {series} {positions}P {pitch} {orientation} {gender}", vals), "CONN PH 2mm");
        assert_eq!(placeholders("{a} x {b:bare}"), vec![("a", false), ("b", true)]);
    }

    #[test]
    fn conditional_params_and_suggestions() {
        let r = Registry::defaults();
        let mut vals = BTreeMap::new();
        vals.insert("diode_type".to_string(), ParamValue::Text("schottky".into()));
        assert!(!r.applies("diode", "zener_voltage", &vals));
        vals.insert("diode_type".to_string(), ParamValue::Text("zener".into()));
        assert!(r.applies("diode", "zener_voltage", &vals));
        assert_eq!(r.suggest("Resistance (Ohms)").as_deref(), Some("resistance"));
        assert_eq!(r.suggest("capacitence").as_deref(), Some("capacitance"));
        assert_eq!(r.suggest("Voltage Rating").as_deref(), Some("voltage_rating"));
        assert_eq!(r.suggest("colour"), None);
    }
}
