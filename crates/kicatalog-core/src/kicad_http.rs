//! KiCad HTTP library responses, built from the index.
//!
//! Behaviour this relies on (KiCad 10.0.8, observed in Milestone 0):
//! - KiCad builds parts from the category list alone and never calls `parts/{id}.json`
//!   when the list carries `fields`, so every list entry is the complete record.
//! - Categories are read only when the library loads (KiCad start), so every part type is
//!   listed even before it has parts.
//! - Placed parts are linked by `name`, so the name is the MPN, which must stay stable.
//! - All values are strings; booleans are "True"/"False".

use serde_json::{Map, Value, json};

use crate::index::{Index, PartEntry};
use crate::{PART_FIELD, registry::Registry};

pub const API_VERSION: &str = "v1";
/// Seconds between KiCad's background refreshes of the part lists (KiCad uses the
/// categories timeout for that poll).
pub const POLL_SECONDS: u32 = 30;
/// Token written into the httplib file; KiCad sends it back as `Authorization: Token <token>`.
pub const TOKEN: &str = "kicatalog";

pub fn root() -> Value {
    json!({ "categories": "", "parts": "" })
}

pub fn categories(index: &Index) -> Value {
    Value::Array(
        index
            .registry
            .types
            .iter()
            .map(|(id, t)| {
                let name = if t.label.is_empty() { id.clone() } else { t.label.clone() };
                json!({ "id": id, "name": name, "description": format!("{name} (KiCatalog)") })
            })
            .collect(),
    )
}

fn kbool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

fn field(value: &str, visible: bool) -> Value {
    json!({ "value": value, "visible": kbool(visible) })
}

/// KiCad's own field keys; exported data never overrides them.
const RESERVED: &[&str] = &["reference", "value", "footprint", "datasheet", "description", "keywords"];

/// The data a part exports to KiCad as (field name, text, visible), per kicad-export.toml.
pub fn exported_fields(reg: &Registry, entry: &PartEntry) -> Vec<(String, String, bool)> {
    let p = &entry.part;
    let mut items: Vec<(String, String, String)> = vec![
        ("mpn".into(), "MPN".into(), p.mpn.clone()),
        ("manufacturer".into(), "Manufacturer".into(), p.manufacturer.clone()),
    ];
    for key in reg.type_params(&p.part_type) {
        if let Some(v) = p.params.get(key)
            && reg.applies(&p.part_type, key, &p.params)
        {
            items.push((key.to_string(), reg.params[key].label.clone(), reg.format(key, v, true)));
        }
    }
    let mut out = Vec::new();
    for (key, label, text) in items {
        let cfg = reg.export.fields.get(&key);
        if !cfg.map_or(reg.export.export_unlisted, |c| c.export) || text.is_empty() {
            continue;
        }
        let name = cfg.and_then(|c| c.name.clone()).unwrap_or(label);
        if RESERVED.contains(&name.to_lowercase().as_str()) || name == PART_FIELD {
            continue;
        }
        out.push((name, text, cfg.is_some_and(|c| c.visible)));
    }
    out
}

/// The full KiCad record for a part, or None if it cannot be served (errors, or its
/// symbol or footprint does not resolve). Such parts are reported in the app instead of
/// being handed to KiCad half-built.
pub fn part_record(index: &Index, entry: &PartEntry) -> Option<Value> {
    if entry.has_errors() {
        return None;
    }
    let p = &entry.part;
    let sym = index.symbol_by_uid(p.symbol.as_deref()?)?;
    let fp = index.footprint_by_uid(p.footprint.as_deref()?)?;
    let t = index.registry.types.get(&p.part_type)?;
    let g = &entry.generated;
    let reference = if sym.info.reference.is_empty() { "U" } else { sym.info.reference.as_str() };
    let mut fields = Map::new();
    fields.insert("reference".into(), field(reference, true));
    fields.insert("value".into(), field(&g.value, true));
    fields.insert("footprint".into(), field(&format!("{}:{}", fp.lib, fp.info.name), false));
    fields.insert("datasheet".into(), field(&p.datasheet, false));
    fields.insert("description".into(), field(&g.description, false));
    fields.insert("keywords".into(), field(&g.keywords, false));
    for (name, text, visible) in exported_fields(&index.registry, entry) {
        fields.insert(name, field(&text, visible));
    }
    fields.insert(PART_FIELD.into(), field(&p.id, false));
    Some(json!({
        "id": p.id,
        "name": p.mpn,
        "symbolIdStr": format!("{}:{}", sym.lib, sym.info.name),
        "description": g.description,
        "keywords": g.keywords,
        "exclude_from_bom": kbool(t.exclude_from_bom),
        "exclude_from_board": kbool(t.exclude_from_board),
        "exclude_from_sim": kbool(t.exclude_from_sim),
        "fields": fields,
    }))
}

/// Records for one category; an unknown category is simply empty (never an error:
/// KiCad 10.0.8 can crash on error responses to its background poll).
pub fn category_parts(index: &Index, category: &str) -> Value {
    let mut parts: Vec<&PartEntry> = index.parts.iter().filter(|e| e.part.part_type == category).collect();
    parts.sort_by(|a, b| a.part.mpn.cmp(&b.part.mpn));
    Value::Array(parts.into_iter().filter_map(|e| part_record(index, e)).collect())
}

pub fn part(index: &Index, id: &str) -> Option<Value> {
    index.part(id).and_then(|e| part_record(index, e))
}

/// Contents of the `.kicad_httplib` file that points KiCad at this server.
pub fn httplib_file(port: u16) -> Value {
    json!({
        "meta": { "version": 1.0 },
        "name": "KiCatalog",
        "description": "Parts served by the KiCatalog app (must be running)",
        "source": {
            "type": "REST_API",
            "api_version": API_VERSION,
            "root_url": format!("http://127.0.0.1:{port}/kicad"),
            "token": TOKEN,
            "timeout_parts_seconds": POLL_SECONDS,
            "timeout_categories_seconds": POLL_SECONDS,
        }
    })
}
