//! Reading and editing symbols inside `kicad_symbol_lib` documents.

use std::collections::BTreeSet;

use kicad_sexpr::{Atom, Document, Layout, List};
use serde::Serialize;

use crate::{Error, Result, UID_PROPERTY};

#[derive(Clone, Debug, Default, Serialize)]
pub struct SymbolInfo {
    pub name: String,
    pub extends: Option<String>,
    pub uid: Option<String>,
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub datasheet: String,
    pub description: String,
    pub keywords: String,
    pub fp_filters: Vec<String>,
    pub pin_count: usize,
    /// Distinct pin numbers, sorted (what a footprint's pads must cover).
    pub pin_numbers: Vec<String>,
    pub unit_count: usize,
    pub is_power: bool,
    /// All properties in file order, including the ones above.
    pub properties: Vec<(String, String)>,
}

/// Top-level symbols of a library document.
pub fn symbols(doc: &Document) -> impl Iterator<Item = &List> {
    doc.root.find_all("symbol")
}

pub fn find<'a>(doc: &'a Document, name: &str) -> Option<&'a List> {
    doc.root.lists().find(|l| l.head() == Some("symbol") && l.value(1).as_deref() == Some(name))
}

pub fn find_mut<'a>(doc: &'a mut Document, name: &str) -> Option<&'a mut List> {
    doc.root.find_keyed_mut("symbol", name)
}

pub fn name(sym: &List) -> String {
    sym.value(1).map(|v| v.into_owned()).unwrap_or_default()
}

pub fn get_property(sym: &List, key: &str) -> Option<String> {
    sym.find_keyed("property", key).and_then(|p| p.value(2)).map(|v| v.into_owned())
}

pub fn info(sym: &List) -> SymbolInfo {
    let prop = |k: &str| get_property(sym, k).unwrap_or_default();
    let name = name(sym);
    let mut units = BTreeSet::new();
    let mut pin_count = 0;
    let mut pin_numbers = BTreeSet::new();
    for sub in sym.find_all("symbol") {
        for pin in sub.find_all("pin") {
            if let Some(n) = pin.find("number").and_then(|n| n.value(1)) {
                pin_numbers.insert(n.into_owned());
            }
        }
        let sub_name = sub.value(1).unwrap_or_default();
        // Unit sub-symbols are named "<name>_<unit>_<bodystyle>"; unit 0 is shared by all units.
        if let Some(rest) = sub_name.strip_prefix(&format!("{name}_"))
            && let Some(unit) = rest.split('_').next().and_then(|u| u.parse::<u32>().ok())
            && unit > 0
        {
            units.insert(unit);
        }
        pin_count += sub.find_all("pin").count();
    }
    SymbolInfo {
        extends: sym.find("extends").and_then(|e| e.value(1)).map(|v| v.into_owned()),
        uid: get_property(sym, UID_PROPERTY),
        reference: prop("Reference"),
        value: prop("Value"),
        footprint: prop("Footprint"),
        datasheet: prop("Datasheet"),
        description: prop("Description"),
        keywords: prop("ki_keywords"),
        fp_filters: prop("ki_fp_filters").split_whitespace().map(String::from).collect(),
        pin_count,
        pin_numbers: pin_numbers.into_iter().collect(),
        unit_count: units.len().max(1),
        is_power: sym.find("power").is_some(),
        properties: sym
            .find_all("property")
            .map(|p| (p.value(1).unwrap_or_default().into_owned(), p.value(2).unwrap_or_default().into_owned()))
            .collect(),
        name,
    }
}

/// A hidden property laid out the way the KiCad 10 symbol editor writes one.
pub fn hidden_property(key: &str, value: &str) -> List {
    List::new("property")
        .with_atom(Atom::string(key))
        .with_atom(Atom::string(value))
        .with_list(
            List::new("at").with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)),
        )
        .with_list(List::new("show_name").with_atom(Atom::symbol("no")))
        .with_list(List::new("do_not_autoplace").with_atom(Atom::symbol("no")))
        .with_list(List::new("hide").with_atom(Atom::symbol("yes")))
        .with_list(List::new("effects").with_list(
            List::new("font").with_list(List::new("size").with_atom(Atom::number(1.27)).with_atom(Atom::number(1.27))),
        ))
}

/// Set a property's value, inserting a new hidden property if missing.
///
/// New properties go where the KiCad 10 Symbol Editor keeps user fields: after the other
/// fields but before KiCad's internal `ki_*` properties (`ki_keywords`, `ki_fp_filters`).
/// Anywhere else, KiCad moves the property on its next save, which rewrites every symbol
/// file of the library (observed in Milestone 1).
pub fn set_property(sym: &mut List, key: &str, value: &str) {
    if let Some(p) = sym.find_keyed_mut("property", key) {
        p.set_atom(2, Atom::string(value));
        return;
    }
    let is_prop = |i: &kicad_sexpr::Item, internal: bool| {
        i.node.as_list().is_some_and(|l| {
            l.head() == Some("property") && l.value(1).is_some_and(|k| k.starts_with("ki_")) == internal
        })
    };
    let at = sym
        .items
        .iter()
        .position(|i| is_prop(i, true))
        .or_else(|| sym.items.iter().rposition(|i| is_prop(i, false)).map(|i| i + 1))
        .or_else(|| sym.position("extends").map(|i| i + 1))
        .unwrap_or(sym.items.len());
    sym.insert_list(at, hidden_property(key, value), Layout::Pretty);
}

pub fn remove_property(sym: &mut List, key: &str) -> bool {
    let pos = sym.items.iter().position(|i| {
        i.node.as_list().is_some_and(|l| l.head() == Some("property") && l.value(1).as_deref() == Some(key))
    });
    match pos {
        Some(p) => {
            sym.remove(p);
            true
        }
        None => false,
    }
}

/// Rename a symbol and its unit sub-symbols ("R_0_1" -> "R2_0_1").
pub fn rename(sym: &mut List, new_name: &str) {
    let old = name(sym);
    sym.set_atom(1, Atom::string(new_name));
    let prefix = format!("{old}_");
    for sub in sym.lists_mut().filter(|l| l.head() == Some("symbol")) {
        let sub_name = sub.value(1).unwrap_or_default().into_owned();
        if let Some(rest) = sub_name.strip_prefix(&prefix) {
            sub.set_atom(1, Atom::string(&format!("{new_name}_{rest}")));
        }
    }
}

pub fn set_extends(sym: &mut List, parent: &str) {
    if let Some(e) = sym.find_mut("extends") {
        e.set_atom(1, Atom::string(parent));
    }
}

/// The single symbol of a one-symbol (symdir) file.
pub fn single(doc: &Document) -> Result<&List> {
    let mut it = symbols(doc);
    match (it.next(), it.next()) {
        (Some(s), None) => Ok(s),
        (None, _) => Err(Error::Invalid("file contains no symbol".into())),
        (Some(_), Some(_)) => Err(Error::Invalid("symdir file contains more than one symbol".into())),
    }
}

pub fn single_mut(doc: &mut Document) -> Result<&mut List> {
    single(doc)?;
    Ok(doc.root.find_mut("symbol").expect("checked above"))
}

/// A one-symbol document holding `name` from a multi-symbol library document, keeping the
/// source's header (version, generator) and formatting.
pub fn extract(doc: &Document, name: &str) -> Result<Document> {
    find(doc, name).ok_or_else(|| Error::NotFound(format!("symbol {name}")))?;
    let mut out = doc.clone();
    out.root.items.retain(|i| match i.node.as_list() {
        Some(l) if l.head() == Some("symbol") => l.value(1).as_deref() == Some(name),
        _ => true,
    });
    Ok(out)
}
