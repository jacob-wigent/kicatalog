//! Schematic checks ("placement lint") and relinking of renamed parts.
//!
//! A part placed from the KiCatalog HTTP library is stored with
//! `(lib_id "<nickname>:<MPN>")` and carries the hidden `KiCatalog_Part` field (its id).
//! The schematic also caches the symbol in `(lib_symbols (symbol "<nickname>:<MPN>" ...))`
//! with unit sub-symbols named `<MPN>_<unit>_<style>` (observed in Milestone 0).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kicad_sexpr::{Atom, Document, List};
use serde::Serialize;

use crate::index::{Index, Severity};
use crate::{Error, Kind, PART_FIELD, Result, fsutil, kicad_http};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    /// A KiCatalog part that matches the library.
    Managed,
    /// A KiCatalog part whose fields differ from the library (run Update Symbols).
    Stale,
    /// A KiCatalog part whose MPN changed since it was placed (fixable by relinking).
    Renamed,
    /// Placed from the KiCatalog library, but the part is no longer in it.
    UnknownPart,
    /// An atomic symbol from the library repo placed directly.
    Atomic,
    /// A symbol from another library (not power symbols or flags).
    Unmanaged,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub file: String,
    pub reference: String,
    pub lib_id: String,
    pub kind: FindingKind,
    pub severity: Severity,
    pub message: String,
    pub part_id: Option<String>,
    /// For renamed parts: the lib_id to relink to.
    pub relink_to: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LintReport {
    pub project: PathBuf,
    pub files: Vec<String>,
    pub findings: Vec<Finding>,
    /// Part id -> references using it in this project.
    pub parts_used: BTreeMap<String, Vec<String>>,
    pub counts: BTreeMap<String, usize>,
    /// KiCad has the project open (lock files present): relinking is refused.
    pub open_in_kicad: bool,
}

/// One placed symbol instance.
#[derive(Clone, Debug)]
pub struct Placed {
    pub reference: String,
    pub lib_id: String,
    pub properties: BTreeMap<String, String>,
    pub is_power: bool,
}

fn property_map(l: &List) -> BTreeMap<String, String> {
    l.find_all("property")
        .filter_map(|p| Some((p.value(1)?.into_owned(), p.value(2).unwrap_or_default().into_owned())))
        .collect()
}

/// Placed symbol instances of a schematic.
pub fn placed_symbols(doc: &Document) -> Vec<Placed> {
    let cache = doc.root.find("lib_symbols");
    let is_power_cached =
        |lib_id: &str| cache.and_then(|c| c.find_keyed("symbol", lib_id)).is_some_and(|s| s.find("power").is_some());
    doc.root
        .find_all("symbol")
        .filter_map(|s| {
            let lib_id = s.find("lib_id")?.value(1)?.into_owned();
            let properties = property_map(s);
            let reference = properties.get("Reference").cloned().unwrap_or_default();
            let is_power = reference.starts_with('#') || is_power_cached(&lib_id);
            Some(Placed { reference, lib_id, properties, is_power })
        })
        .collect()
}

/// The folder of a project given as a folder, a .kicad_pro or a .kicad_sch path.
pub fn project_dir(project: &Path) -> Result<PathBuf> {
    if project.is_dir() {
        return Ok(project.to_path_buf());
    }
    match project.parent() {
        Some(p) if project.is_file() => Ok(p.to_path_buf()),
        _ => Err(Error::NotFound(format!("project {}", project.display()))),
    }
}

fn schematic_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for p in fsutil::list_dir(dir)? {
        let name = fsutil::file_name(&p);
        if p.is_dir() {
            if !name.starts_with('.') && !name.ends_with("-backups") {
                schematic_files(&p, out)?;
            }
        } else if name.ends_with(".kicad_sch") {
            out.push(p);
        }
    }
    Ok(())
}

/// KiCad keeps `~<file>.lck` lock files next to open projects and documents.
pub fn open_in_kicad(dir: &Path) -> bool {
    fsutil::list_dir(dir)
        .map(|v| {
            v.iter().any(|p| {
                let n = fsutil::file_name(p);
                n.starts_with('~') && n.ends_with(".lck")
            })
        })
        .unwrap_or(false)
}

fn field_key(record_key: &str) -> String {
    match record_key {
        "value" => "Value".into(),
        "footprint" => "Footprint".into(),
        "datasheet" => "Datasheet".into(),
        "description" => "Description".into(),
        other => other.into(),
    }
}

/// Check every schematic of a project against the library.
pub fn lint_project(index: &Index, http_nickname: &str, project: &Path) -> Result<LintReport> {
    let dir = project_dir(project)?;
    let mut files = Vec::new();
    schematic_files(&dir, &mut files)?;
    let atomic_libs: Vec<&str> =
        index.libraries.iter().filter(|l| l.kind == Kind::Symbol).map(|l| l.name.as_str()).collect();
    let mut report = LintReport { project: dir.clone(), open_in_kicad: open_in_kicad(&dir), ..Default::default() };
    for file in &files {
        let rel = fsutil::rel(&dir, file);
        report.files.push(rel.clone());
        let doc = fsutil::read_doc(file)?;
        let mut seen = std::collections::HashSet::new();
        for placed in placed_symbols(&doc) {
            // Multi-unit symbols appear once per unit; report each reference once. Unannotated
            // references ("C?") are shared by different symbols, so those are all reported.
            if !placed.reference.ends_with('?') && !seen.insert((placed.reference.clone(), placed.lib_id.clone())) {
                continue;
            }
            if let Some(f) = classify(index, http_nickname, &atomic_libs, &rel, &placed) {
                if let (Some(id), FindingKind::Managed | FindingKind::Stale | FindingKind::Renamed) =
                    (&f.part_id, &f.kind)
                {
                    report.parts_used.entry(id.clone()).or_default().push(placed.reference.clone());
                }
                report.findings.push(f);
            }
        }
    }
    for f in &report.findings {
        let key = serde_json::to_value(&f.kind).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        *report.counts.entry(key).or_default() += 1;
    }
    report.findings.sort_by(|a, b| (a.severity, &a.file, &a.reference).cmp(&(b.severity, &b.file, &b.reference)));
    Ok(report)
}

fn classify(index: &Index, nick: &str, atomic_libs: &[&str], file: &str, p: &Placed) -> Option<Finding> {
    let (lib, name) = p.lib_id.split_once(':').unwrap_or(("", p.lib_id.as_str()));
    let part_field = p.properties.get(PART_FIELD).filter(|s| !s.is_empty());
    let mk = |kind, severity, message: String, part_id: Option<String>, relink_to: Option<String>| Finding {
        file: file.to_string(),
        reference: p.reference.clone(),
        lib_id: p.lib_id.clone(),
        kind,
        severity,
        message,
        part_id,
        relink_to,
    };
    if lib == nick || part_field.is_some() {
        let entry = match part_field {
            Some(id) => index.part(id),
            None => index.part_by_mpn(name),
        };
        let Some(entry) = entry else {
            return Some(mk(
                FindingKind::UnknownPart,
                Severity::Warning,
                format!("{name} is not in the library any more (deleted?)"),
                part_field.cloned(),
                None,
            ));
        };
        let id = Some(entry.part.id.clone());
        if entry.part.mpn != name {
            return Some(mk(
                FindingKind::Renamed,
                Severity::Error,
                format!("placed as {name}, but the part is now {}; relink to keep updates working", entry.part.mpn),
                id,
                Some(format!("{nick}:{}", entry.part.mpn)),
            ));
        }
        if let Some(rec) = kicad_http::part_record(index, entry) {
            let mut stale = Vec::new();
            if let Some(fields) = rec["fields"].as_object() {
                for (k, v) in fields {
                    if matches!(k.as_str(), "reference" | "keywords") {
                        continue;
                    }
                    let want = v["value"].as_str().unwrap_or_default();
                    let have = p.properties.get(&field_key(k)).map(String::as_str).unwrap_or_default();
                    if want != have && !(k == "datasheet" && want.is_empty() && have == "~") {
                        stale.push(field_key(k));
                    }
                }
            }
            if !stale.is_empty() {
                return Some(mk(
                    FindingKind::Stale,
                    Severity::Info,
                    format!("out of date ({}); run Tools → Update Symbols from Library in KiCad", stale.join(", ")),
                    id,
                    None,
                ));
            }
        }
        return Some(mk(FindingKind::Managed, Severity::Info, format!("KiCatalog part {name}"), id, None));
    }
    if p.is_power {
        return None;
    }
    if atomic_libs.contains(&lib) {
        return Some(mk(
            FindingKind::Atomic,
            Severity::Error,
            format!("atomic symbol {} placed directly; replace it with a KiCatalog part", p.lib_id),
            None,
            None,
        ));
    }
    Some(mk(
        FindingKind::Unmanaged,
        Severity::Warning,
        format!("{} is not a KiCatalog part", if lib.is_empty() { name } else { &p.lib_id }),
        None,
        None,
    ))
}

/// Rewrite `lib_id`s of renamed parts (and their cached symbols) in a project's
/// schematics. Refuses while KiCad has the project open; backs up each file it changes.
pub fn relink_project(index: &Index, http_nickname: &str, project: &Path, backup_dir: &Path) -> Result<Vec<String>> {
    let report = lint_project(index, http_nickname, project)?;
    if report.open_in_kicad {
        return Err(Error::Conflict("the project is open in KiCad; close it first".into()));
    }
    let mut by_file: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for f in report.findings.iter().filter(|f| f.kind == FindingKind::Renamed) {
        if let Some(to) = &f.relink_to {
            by_file.entry(f.file.as_str()).or_default().push((f.lib_id.as_str(), to.as_str()));
        }
    }
    let mut changes = Vec::new();
    for (rel, renames) in by_file {
        let path = report.project.join(rel);
        let mut doc = fsutil::read_doc(&path)?;
        let mut renames = renames;
        renames.sort();
        renames.dedup();
        for (from, to) in &renames {
            relink(&mut doc, from, to);
            changes.push(format!("{rel}: {from} -> {to}"));
        }
        std::fs::create_dir_all(backup_dir).map_err(Error::io(backup_dir))?;
        let backup = backup_dir.join(rel.replace('/', "__"));
        std::fs::copy(&path, &backup).map_err(Error::io(&backup))?;
        fsutil::write_doc(&path, &doc)?;
    }
    Ok(changes)
}

/// Point every instance of `from` (a lib_id) at `to`, and rename or drop the cached symbol.
pub fn relink(doc: &mut Document, from: &str, to: &str) {
    for s in doc.root.lists_mut().filter(|l| l.head() == Some("symbol")) {
        if let Some(l) = s.find_mut("lib_id")
            && l.value(1).as_deref() == Some(from)
        {
            l.set_atom(1, Atom::string(to));
        }
    }
    let Some(cache) = doc.root.find_mut("lib_symbols") else { return };
    let has_target = cache.find_keyed("symbol", to).is_some();
    let pos = cache.items.iter().position(|i| {
        i.node.as_list().is_some_and(|l| l.head() == Some("symbol") && l.value(1).as_deref() == Some(from))
    });
    let Some(pos) = pos else { return };
    if has_target {
        cache.remove(pos);
        return;
    }
    let sym = cache.items[pos].node.as_list_mut().expect("symbol is a list");
    sym.set_atom(1, Atom::string(to));
    let old_name = from.split_once(':').map_or(from, |(_, n)| n);
    let new_name = to.split_once(':').map_or(to, |(_, n)| n);
    let prefix = format!("{old_name}_");
    for sub in sym.lists_mut().filter(|l| l.head() == Some("symbol")) {
        let n = sub.value(1).unwrap_or_default().into_owned();
        if let Some(rest) = n.strip_prefix(&prefix) {
            sub.set_atom(1, Atom::string(&format!("{new_name}_{rest}")));
        }
    }
}
