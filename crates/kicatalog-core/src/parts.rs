//! Parts: one TOML file per part under `parts/<type>/<MPN>.toml`, each linking one symbol
//! and one footprint by their `KiCatalog_UID`.
//!
//! ```toml
//! id = "3f1c…"
//! type = "resistor"
//! mpn = "RC0603FR-0710KL"
//! manufacturer = "Yageo"
//! symbol = "0b1b…"     # Passives:R
//! footprint = "52aa…"  # Passives:R_0603_1608Metric
//!
//! [params]
//! package = "0603"
//! mounting = "smd"
//! resistance = 10000.0 # 10kΩ
//! ```
//!
//! The comments are display hints rewritten on every save; the ids are the truth.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, Value};

use crate::index::{Index, Severity};
use crate::registry::{ParamKind, ParamValue, Registry, render};
use crate::{Error, Result, fsutil};

pub const PARTS_DIR: &str = "parts";
const KNOWN_KEYS: &[&str] = &[
    "id",
    "type",
    "mpn",
    "manufacturer",
    "datasheet",
    "symbol",
    "footprint",
    "value",
    "description",
    "keywords",
    "params",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Part {
    pub id: String,
    #[serde(rename = "type")]
    pub part_type: String,
    pub mpn: String,
    pub manufacturer: String,
    #[serde(default)]
    pub datasheet: String,
    /// `KiCatalog_UID` of the symbol.
    #[serde(default)]
    pub symbol: Option<String>,
    /// `KiCatalog_UID` of the footprint.
    #[serde(default)]
    pub footprint: Option<String>,
    /// Overrides the generated Value.
    #[serde(default)]
    pub value: Option<String>,
    /// Overrides the generated description.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub keywords: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamValue>,
}

/// Text generated from a part and the registry.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Generated {
    pub value: String,
    pub description: String,
    pub keywords: String,
    /// Formatted parameter values ("10kΩ").
    pub params: BTreeMap<String, String>,
    /// Full-precision text for each parameter, for pre-filling the editor ("12.345kΩ").
    pub inputs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct PartIssue {
    /// "mpn", "symbol", "params.resistance", ... ("" for the part as a whole).
    pub field: String,
    pub severity: Severity,
    pub message: String,
}

impl PartIssue {
    fn new(field: impl Into<String>, severity: Severity, message: impl Into<String>) -> PartIssue {
        PartIssue { field: field.into(), severity, message: message.into() }
    }
}

pub fn part_path(root: &Path, part_type: &str, mpn: &str) -> PathBuf {
    root.join(PARTS_DIR).join(part_type).join(format!("{}.toml", fsutil::file_stem_for(mpn)))
}

fn to_param(v: &toml::Value) -> Option<ParamValue> {
    Some(match v {
        toml::Value::Boolean(b) => ParamValue::Bool(*b),
        toml::Value::Integer(i) => ParamValue::Int(*i),
        toml::Value::Float(f) => ParamValue::Number(*f),
        toml::Value::String(s) => ParamValue::Text(s.clone()),
        _ => return None,
    })
}

/// Parse a part file. Structural oddities (unknown keys, odd value types) come back as
/// issues rather than errors, so the part still shows up for fixing.
pub fn parse(text: &str) -> std::result::Result<(Part, Vec<PartIssue>), String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut issues = Vec::new();
    for k in table.keys().filter(|k| !KNOWN_KEYS.contains(&k.as_str())) {
        issues.push(PartIssue::new(k.clone(), Severity::Warning, format!("unknown key {k} in part file")));
    }
    let s = |k: &str| table.get(k).and_then(|v| v.as_str()).map(String::from);
    let mut params = BTreeMap::new();
    match table.get("params") {
        None => {}
        Some(toml::Value::Table(t)) => {
            for (k, v) in t {
                match to_param(v) {
                    Some(p) => {
                        params.insert(k.clone(), p);
                    }
                    None => issues.push(PartIssue::new(
                        format!("params.{k}"),
                        Severity::Error,
                        "value must be a number, text or true/false",
                    )),
                }
            }
        }
        Some(_) => issues.push(PartIssue::new("params", Severity::Error, "params must be a table")),
    }
    let part = Part {
        id: s("id").unwrap_or_default(),
        part_type: s("type").unwrap_or_default(),
        mpn: s("mpn").unwrap_or_default(),
        manufacturer: s("manufacturer").unwrap_or_default(),
        datasheet: s("datasheet").unwrap_or_default(),
        symbol: s("symbol").filter(|v| !v.is_empty()),
        footprint: s("footprint").filter(|v| !v.is_empty()),
        value: s("value").filter(|v| !v.is_empty()),
        description: s("description").filter(|v| !v.is_empty()),
        keywords: s("keywords").unwrap_or_default(),
        params,
    };
    Ok((part, issues))
}

/// Hints written as comments next to ids and numbers.
#[derive(Default)]
pub struct WriteHints {
    pub symbol: Option<String>,
    pub footprint: Option<String>,
    pub params: BTreeMap<String, String>,
}

fn commented(v: impl Into<Value>, comment: Option<&str>) -> Item {
    let mut v: Value = v.into();
    if let Some(c) = comment.filter(|c| !c.is_empty()) {
        v.decor_mut().set_suffix(format!(" # {c}"));
    }
    Item::Value(v)
}

fn param_value(v: &ParamValue) -> Value {
    match v {
        ParamValue::Bool(b) => (*b).into(),
        ParamValue::Int(i) => (*i).into(),
        ParamValue::Number(f) => (*f).into(),
        ParamValue::Text(s) => s.as_str().into(),
    }
}

/// Serialise a part. With `existing` file text, keys keep their place and any comments
/// the user wrote elsewhere in the file survive.
pub fn to_toml(part: &Part, existing: Option<&str>, hints: &WriteHints) -> String {
    let mut doc: DocumentMut = existing.and_then(|t| t.parse().ok()).unwrap_or_default();
    let mut set = |key: &str, v: Option<Item>| match v {
        Some(item) => {
            doc[key] = item;
        }
        None => {
            doc.remove(key);
        }
    };
    let text = |s: &str| (!s.is_empty()).then(|| toml_edit::value(s));
    set("id", text(&part.id));
    set("type", text(&part.part_type));
    set("mpn", text(&part.mpn));
    set("manufacturer", text(&part.manufacturer));
    set("datasheet", text(&part.datasheet));
    set("symbol", part.symbol.as_deref().map(|u| commented(u, hints.symbol.as_deref())));
    set("footprint", part.footprint.as_deref().map(|u| commented(u, hints.footprint.as_deref())));
    set("value", part.value.as_deref().and_then(text));
    set("description", part.description.as_deref().and_then(text));
    set("keywords", text(&part.keywords));
    if !doc.contains_table("params") {
        doc["params"] = Item::Table(Table::new());
    }
    let params = doc["params"].as_table_mut().expect("params is a table");
    let stale: Vec<String> =
        params.iter().map(|(k, _)| k.to_string()).filter(|k| !part.params.contains_key(k)).collect();
    for k in stale {
        params.remove(&k);
    }
    for (k, v) in &part.params {
        let hint = match v {
            ParamValue::Number(_) => hints.params.get(k).map(String::as_str),
            _ => None,
        };
        params[k.as_str()] = commented(param_value(v), hint);
    }
    doc.to_string()
}

/// Generated Value, description, keywords and formatted parameters.
pub fn generate(reg: &Registry, part: &Part) -> Generated {
    let lookup = |name: &str, bare: bool| -> Option<String> {
        match name {
            "mpn" => Some(part.mpn.clone()),
            "manufacturer" => Some(part.manufacturer.clone()),
            _ => {
                let v = part.params.get(name)?;
                reg.applies(&part.part_type, name, &part.params).then(|| reg.format(name, v, !bare))
            }
        }
    };
    let t = reg.types.get(&part.part_type);
    let pick = |over: &Option<String>, template: Option<&String>| {
        over.clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| template.map(|t| render(t, lookup)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| part.mpn.clone())
    };
    let value = pick(&part.value, t.map(|t| &t.value));
    let description = pick(&part.description, t.map(|t| &t.description));
    let params: BTreeMap<String, String> = part
        .params
        .iter()
        .map(|(k, v)| (k.clone(), if reg.params.contains_key(k) { reg.format(k, v, true) } else { format!("{v:?}") }))
        .collect();
    // KiCad's chooser searches name, description and keywords only, so put the searchable
    // facts (manufacturer, package, values with and without units) into the keywords.
    let mut words: Vec<String> = Vec::new();
    let mut push = |w: &str| {
        for t in w.split_whitespace() {
            if !words.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                words.push(t.to_string());
            }
        }
    };
    push(&part.keywords);
    push(&part.part_type);
    push(&part.manufacturer);
    push(&part.mpn);
    push(&value);
    for (k, v) in &part.params {
        if reg.params.get(k).is_some_and(|d| d.kind != ParamKind::Bool) {
            push(&reg.format(k, v, true));
            push(&reg.format(k, v, false));
        }
    }
    let inputs: BTreeMap<String, String> = part
        .params
        .iter()
        .filter(|(k, _)| reg.params.contains_key(*k))
        .map(|(k, v)| (k.clone(), reg.format_input(k, v)))
        .collect();
    Generated { value, description, keywords: words.join(" "), params, inputs }
}

/// Registry and link checks for one part (duplicates across parts are checked by the index).
pub fn check(reg: &Registry, index: &Index, part: &Part) -> Vec<PartIssue> {
    let mut out = Vec::new();
    let err = |f: &str, m: String| PartIssue::new(f, Severity::Error, m);
    if part.id.is_empty() {
        out.push(err("id", "part has no id".into()));
    }
    if part.mpn.trim().is_empty() {
        out.push(err("mpn", "MPN is required".into()));
    } else if part.mpn.contains(':') {
        out.push(err("mpn", "MPN must not contain ':' (KiCad uses it as the library separator)".into()));
    }
    if part.manufacturer.trim().is_empty() {
        out.push(err("manufacturer", "manufacturer is required".into()));
    }
    let known_type = reg.types.contains_key(&part.part_type);
    if !known_type {
        out.push(err("type", format!("unknown part type {:?}", part.part_type)));
    }
    let sym = part.symbol.as_deref().map(|u| (u, index.symbol_by_uid(u)));
    let fp = part.footprint.as_deref().map(|u| (u, index.footprint_by_uid(u)));
    match sym {
        None => out.push(err("symbol", "no symbol chosen".into())),
        Some((u, None)) => out.push(err("symbol", format!("symbol {u} is not in the library"))),
        Some(_) => {}
    }
    match fp {
        None => out.push(err("footprint", "no footprint chosen".into())),
        Some((u, None)) => out.push(err("footprint", format!("footprint {u} is not in the library"))),
        Some(_) => {}
    }
    if let (Some((_, Some(s))), Some((_, Some(f)))) = (sym, fp) {
        let missing: Vec<&str> =
            s.info.pin_numbers.iter().filter(|p| !f.info.pad_names.contains(p)).map(String::as_str).collect();
        if !missing.is_empty() && !f.info.pad_names.is_empty() {
            out.push(PartIssue::new(
                "footprint",
                Severity::Warning,
                format!("symbol pin(s) {} have no matching pad in {}:{}", missing.join(", "), f.lib, f.info.name),
            ));
        }
    }
    if known_type {
        let applicable = reg.type_params(&part.part_type);
        for p in &applicable {
            if reg.is_required(&part.part_type, p)
                && reg.applies(&part.part_type, p, &part.params)
                && !part.params.contains_key(*p)
            {
                out.push(err(&format!("params.{p}"), format!("{} is required", reg.params[*p].label)));
            }
        }
        for (k, v) in &part.params {
            let field = format!("params.{k}");
            if !reg.params.contains_key(k) {
                let hint = reg.suggest(k).map(|s| format!(" (did you mean {s}?)")).unwrap_or_default();
                out.push(PartIssue::new(field, Severity::Warning, format!("unknown parameter {k}{hint}")));
            } else if !applicable.contains(&k.as_str()) {
                out.push(PartIssue::new(
                    field,
                    Severity::Warning,
                    format!("{k} is not a parameter of {}", part.part_type),
                ));
            } else if let Err(e) = reg.check_value(k, v) {
                out.push(err(&field, e));
            }
        }
    }
    out
}

/// What the part editor sends: parameter values as typed ("10k", "x7r").
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PartInput {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub part_type: String,
    pub mpn: String,
    pub manufacturer: String,
    #[serde(default)]
    pub datasheet: String,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub footprint: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub keywords: String,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

/// Turn editor input into a part; parse failures come back as issues on that field.
pub fn from_input(reg: &Registry, input: &PartInput) -> (Part, Vec<PartIssue>) {
    let mut issues = Vec::new();
    let mut params = BTreeMap::new();
    for (k, raw) in &input.params {
        if raw.trim().is_empty() {
            continue;
        }
        match reg.parse_input(k, raw) {
            Ok(v) => {
                params.insert(k.clone(), v);
            }
            Err(e) => issues.push(PartIssue::new(format!("params.{k}"), Severity::Error, e)),
        }
    }
    let trim = |s: &str| s.trim().to_string();
    let opt = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let part = Part {
        id: input.id.clone().filter(|s| !s.is_empty()).unwrap_or_else(crate::new_uid),
        part_type: trim(&input.part_type),
        mpn: trim(&input.mpn),
        manufacturer: trim(&input.manufacturer),
        datasheet: trim(&input.datasheet),
        symbol: opt(&input.symbol),
        footprint: opt(&input.footprint),
        value: opt(&input.value),
        description: opt(&input.description),
        keywords: trim(&input.keywords),
        params,
    };
    (part, issues)
}

/// Comment hints for a part file.
pub fn hints(reg: &Registry, index: &Index, part: &Part) -> WriteHints {
    WriteHints {
        symbol: part
            .symbol
            .as_deref()
            .and_then(|u| index.symbol_by_uid(u))
            .map(|s| format!("{}:{}", s.lib, s.info.name)),
        footprint: part
            .footprint
            .as_deref()
            .and_then(|u| index.footprint_by_uid(u))
            .map(|f| format!("{}:{}", f.lib, f.info.name)),
        params: generate(reg, part).params,
    }
}

/// Everything the editor and save need to know about an input: the parsed part, all
/// issues (including a duplicate MPN), the generated text and the resolved links.
pub fn evaluate(index: &Index, input: &PartInput) -> crate::index::PartEntry {
    let reg = &index.registry;
    let (part, mut issues) = from_input(reg, input);
    // A value that failed to parse is also "missing"; report it once, as the parse error.
    let unparsed: Vec<String> = issues.iter().map(|i| i.field.clone()).collect();
    issues.extend(
        check(reg, index, &part)
            .into_iter()
            .filter(|i| !(unparsed.contains(&i.field) && i.message.ends_with("is required"))),
    );
    if let Some(other) = index.part_by_mpn(&part.mpn).filter(|o| o.part.id != part.id) {
        issues.push(PartIssue::new(
            "mpn",
            Severity::Error,
            format!("another part already uses this MPN ({})", other.path),
        ));
    }
    let generated = generate(reg, &part);
    let symbol_ref =
        part.symbol.as_deref().and_then(|u| index.symbol_by_uid(u)).map(|s| format!("{}:{}", s.lib, s.info.name));
    let footprint_ref =
        part.footprint.as_deref().and_then(|u| index.footprint_by_uid(u)).map(|f| format!("{}:{}", f.lib, f.info.name));
    crate::index::PartEntry { part, path: String::new(), symbol_ref, footprint_ref, generated, issues }
}

pub fn read_file(path: &Path) -> Result<(Part, Vec<PartIssue>)> {
    let text = fsutil::read(path)?;
    parse(&text).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Part {
        let mut params = BTreeMap::new();
        params.insert("package".into(), ParamValue::Text("0603".into()));
        params.insert("mounting".into(), ParamValue::Text("smd".into()));
        params.insert("resistance".into(), ParamValue::Number(10e3));
        params.insert("tolerance".into(), ParamValue::Number(1.0));
        params.insert("power".into(), ParamValue::Number(0.1));
        Part {
            id: "p-1".into(),
            part_type: "resistor".into(),
            mpn: "RC0603FR-0710KL".into(),
            manufacturer: "Yageo".into(),
            symbol: Some("sym-uid".into()),
            footprint: Some("fp-uid".into()),
            params,
            ..Default::default()
        }
    }

    #[test]
    fn generated_text_follows_the_registry() {
        let g = generate(&Registry::defaults(), &sample());
        assert_eq!(g.value, "10k");
        assert_eq!(g.description, "RES 10kΩ 1% 100mW 0603");
        for w in ["Yageo", "RC0603FR-0710KL", "0603", "10kΩ", "10k", "1%"] {
            assert!(g.keywords.split(' ').any(|k| k == w), "{w} missing from {}", g.keywords);
        }
    }

    #[test]
    fn toml_roundtrip_and_comments() {
        let reg = Registry::defaults();
        let part = sample();
        let hints = WriteHints {
            symbol: Some("Passives:R".into()),
            footprint: Some("Passives:R_0603_1608Metric".into()),
            params: generate(&reg, &part).params,
        };
        let text = to_toml(&part, None, &hints);
        assert!(text.starts_with("id = \"p-1\"\ntype = \"resistor\"\n"), "{text}");
        assert!(text.contains("symbol = \"sym-uid\" # Passives:R\n"), "{text}");
        assert!(text.contains("\n[params]\n"), "{text}");
        assert!(text.contains("resistance = 10000.0 # 10kΩ\n"), "{text}");
        assert!(text.contains("package = \"0603\"\n"), "{text}");
        let (back, issues) = parse(&text).unwrap();
        assert!(issues.is_empty());
        assert_eq!(back, part);
        // Editing keeps user comments and key order; removed params disappear.
        let edited_src = text.replace("id = \"p-1\"", "# my note\nid = \"p-1\"");
        let mut changed = part.clone();
        changed.params.remove("power");
        changed.manufacturer = "YAGEO".into();
        let out = to_toml(&changed, Some(&edited_src), &hints);
        assert!(out.starts_with("# my note\nid = \"p-1\""), "{out}");
        assert!(out.contains("manufacturer = \"YAGEO\"") && !out.contains("power ="), "{out}");
    }

    #[test]
    fn input_parsing_reports_field_errors() {
        let reg = Registry::defaults();
        let mut input = PartInput {
            part_type: "capacitor".into(),
            mpn: " CL10A106KP8NNNC ".into(),
            manufacturer: "Samsung".into(),
            ..Default::default()
        };
        input.params.insert("capacitance".into(), "10u".into());
        input.params.insert("dielectric".into(), "x5r".into());
        input.params.insert("voltage_rating".into(), "ten volts".into());
        input.params.insert("tolerance".into(), "".into());
        let (part, issues) = from_input(&reg, &input);
        assert_eq!(part.mpn, "CL10A106KP8NNNC");
        assert_eq!(part.params["capacitance"], ParamValue::Number(10e-6));
        assert_eq!(part.params["dielectric"], ParamValue::Text("X5R".into()));
        assert!(!part.params.contains_key("tolerance"));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].field, "params.voltage_rating");
    }
}
