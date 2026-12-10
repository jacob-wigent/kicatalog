//! Reading and editing `footprint` documents (`.kicad_mod`).

use std::collections::BTreeSet;

use kicad_sexpr::{Atom, Document, Layout, List};
use serde::Serialize;

use crate::UID_PROPERTY;

#[derive(Clone, Debug, Default, Serialize)]
pub struct FootprintInfo {
    pub name: String,
    pub uid: Option<String>,
    pub description: String,
    pub tags: String,
    /// Number of `pad` entries.
    pub pad_count: usize,
    /// Number of distinct non-empty pad numbers (what a symbol's pins must match).
    pub pad_numbers: usize,
    /// The distinct non-empty pad numbers, sorted.
    pub pad_names: Vec<String>,
    pub attributes: Vec<String>,
    pub models: Vec<String>,
    pub properties: Vec<(String, String)>,
}

pub fn name(doc: &Document) -> String {
    doc.root.value(1).map(|v| v.into_owned()).unwrap_or_default()
}

pub fn get_property(doc: &Document, key: &str) -> Option<String> {
    doc.root.find_keyed("property", key).and_then(|p| p.value(2)).map(|v| v.into_owned())
}

pub fn info(doc: &Document) -> FootprintInfo {
    let root = &doc.root;
    let text = |head: &str| root.find(head).and_then(|l| l.value(1)).map(|v| v.into_owned()).unwrap_or_default();
    let pads: Vec<&List> = root.find_all("pad").collect();
    let numbers: BTreeSet<String> =
        pads.iter().filter_map(|p| p.value(1)).map(|v| v.into_owned()).filter(|n| !n.is_empty()).collect();
    FootprintInfo {
        name: name(doc),
        uid: get_property(doc, UID_PROPERTY),
        description: text("descr"),
        tags: text("tags"),
        pad_count: pads.len(),
        pad_numbers: numbers.len(),
        pad_names: numbers.into_iter().collect(),
        attributes: root
            .find("attr")
            .map(|a| a.items.iter().skip(1).filter_map(|i| i.node.as_atom()).map(|a| a.value().into_owned()).collect())
            .unwrap_or_default(),
        models: root.find_all("model").filter_map(|m| m.value(1)).map(|v| v.into_owned()).collect(),
        properties: root
            .find_all("property")
            .map(|p| (p.value(1).unwrap_or_default().into_owned(), p.value(2).unwrap_or_default().into_owned()))
            .collect(),
    }
}

/// A hidden property laid out the way the KiCad 10 Footprint Editor writes one, including
/// the per-item `uuid` it adds on save (so a later KiCad save does not add one).
pub fn hidden_property(key: &str, value: &str, uuid: &str) -> List {
    List::new("property")
        .with_atom(Atom::string(key))
        .with_atom(Atom::string(value))
        .with_list(
            List::new("at").with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)),
        )
        .with_list(List::new("layer").with_atom(Atom::string("F.Fab")))
        .with_list(List::new("hide").with_atom(Atom::symbol("yes")))
        .with_list(List::new("uuid").with_atom(Atom::string(uuid)))
        .with_list(
            List::new("effects").with_list(
                List::new("font")
                    .with_list(List::new("size").with_atom(Atom::number(1.0)).with_atom(Atom::number(1.0)))
                    .with_list(List::new("thickness").with_atom(Atom::number(0.15))),
            ),
        )
}

/// Set a property's value, appending a new hidden property after the existing ones if
/// missing. KiCad keeps user properties in file order (checked against a Footprint Editor
/// save in Milestone 1), so appending is stable.
pub fn set_property(doc: &mut Document, key: &str, value: &str) {
    set_property_with_uuid(doc, key, value, &crate::new_uid());
}

pub fn set_property_with_uuid(doc: &mut Document, key: &str, value: &str, uuid: &str) {
    let root = &mut doc.root;
    if let Some(p) = root.find_keyed_mut("property", key) {
        p.set_atom(2, Atom::string(value));
        return;
    }
    let after = root
        .items
        .iter()
        .rposition(|i| i.node.as_list().is_some_and(|l| l.head() == Some("property")))
        .map(|i| i + 1)
        .unwrap_or(root.items.len());
    root.insert_list(after, hidden_property(key, value, uuid), Layout::Pretty);
}

pub fn rename(doc: &mut Document, new_name: &str) {
    doc.root.set_atom(1, Atom::string(new_name));
}

/// Rewrite every `(model "...")` path with `f`; returns true if anything changed.
pub fn map_models(doc: &mut Document, mut f: impl FnMut(&str) -> Option<String>) -> bool {
    let mut changed = false;
    for m in doc.root.lists_mut().filter(|l| l.head() == Some("model")) {
        let old = m.value(1).unwrap_or_default().into_owned();
        if let Some(new) = f(&old)
            && new != old
        {
            m.set_atom(1, Atom::string(&new));
            changed = true;
        }
    }
    changed
}
