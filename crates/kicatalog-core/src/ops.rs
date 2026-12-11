//! File-manager operations on the library repo.
//!
//! Every operation validates against a fresh [`Index`], changes files, and returns the
//! paths it touched plus a commit message. The caller rebuilds the index and commits.

use std::path::{Path, PathBuf};

use kicad_sexpr::Document;
use serde::Serialize;

use crate::index::{Index, LibFormat, resolve_model_path};
use crate::repo::{LibraryRepo, SYMLIB_SUFFIX};
use crate::stock::Stock;
use crate::{Error, Kind, Result, UID_PROPERTY, footprint, fsutil, new_uid, symbol};

#[derive(Clone, Debug, Serialize)]
pub struct OpOutcome {
    pub message: String,
    #[serde(skip)]
    pub touched: Vec<PathBuf>,
    /// Non-fatal notes for the user (e.g. a 3D model that could not be copied).
    pub warnings: Vec<String>,
    /// Extra lines for the commit message body (e.g. each item of a batch import).
    #[serde(skip)]
    pub details: Vec<String>,
}

impl OpOutcome {
    fn new(message: String, touched: Vec<PathBuf>) -> OpOutcome {
        OpOutcome { message, touched, warnings: Vec::new(), details: Vec::new() }
    }

    /// The full commit message: the summary line plus any detail lines.
    pub fn commit_message(&self) -> String {
        if self.details.is_empty() {
            self.message.clone()
        } else {
            format!("{}\n\n{}", self.message, self.details.iter().map(|d| format!("- {d}")).collect::<Vec<_>>().join("\n"))
        }
    }
}

pub struct Ctx<'a> {
    pub repo: &'a LibraryRepo,
    pub index: &'a Index,
    /// `kicad-cli`, used to normalise imported footprints. Without it imports still work
    /// but KiCad's first save of the footprint will also reformat it.
    pub kicad_cli: Option<&'a std::path::Path>,
}

impl Ctx<'_> {
    fn require_editable_lib(&self, kind: Kind, lib: &str) -> Result<()> {
        let entry =
            self.index.library(kind, lib).ok_or_else(|| Error::NotFound(format!("{} library {lib}", kind.label())))?;
        if entry.format == LibFormat::SingleFile {
            return Err(Error::Invalid(format!("{lib} is a single-file library; convert it to a symdir first")));
        }
        Ok(())
    }

    fn require_item(&self, kind: Kind, lib: &str, name: &str) -> Result<PathBuf> {
        let rel = match kind {
            Kind::Symbol => self.index.symbol(lib, name).map(|s| &s.path),
            Kind::Footprint => self.index.footprint(lib, name).map(|f| &f.path),
        }
        .ok_or_else(|| Error::NotFound(format!("{} {lib}:{name}", kind.label())))?;
        Ok(self.repo.root().join(rel))
    }

    fn require_free(&self, kind: Kind, lib: &str, name: &str) -> Result<PathBuf> {
        let exists = match kind {
            Kind::Symbol => self.index.symbol(lib, name).is_some(),
            Kind::Footprint => self.index.footprint(lib, name).is_some(),
        };
        let path = self.repo.item_path(kind, lib, name);
        if exists || path.exists() {
            return Err(Error::Conflict(format!("{lib} already contains a {} named {name}", kind.label())));
        }
        Ok(path)
    }

    /// Load a symbol as a one-symbol document (from a symdir file or a single-file library).
    fn symbol_doc(&self, lib: &str, name: &str) -> Result<Document> {
        let path = self.require_item(Kind::Symbol, lib, name)?;
        let doc = fsutil::read_doc(&path)?;
        if path.is_file() && fsutil::file_name(&path).ends_with(SYMLIB_SUFFIX) && symbol::symbols(&doc).count() > 1 {
            return symbol::extract(&doc, name);
        }
        Ok(doc)
    }
}

// ---------------------------------------------------------------- libraries

pub fn create_library(cx: &Ctx, kind: Kind, name: &str) -> Result<OpOutcome> {
    fsutil::validate_library_name(name)?;
    let dir = cx.repo.library_dir(kind, name);
    let single = cx.repo.kind_dir(kind).join(format!("{name}{SYMLIB_SUFFIX}"));
    if cx.index.library(kind, name).is_some() || dir.exists() || (kind == Kind::Symbol && single.exists()) {
        return Err(Error::Conflict(format!("{} library {name} already exists", kind.label())));
    }
    std::fs::create_dir_all(&dir).map_err(Error::io(&dir))?;
    // Git does not track empty folders; KiCad ignores files with other extensions.
    let keep = dir.join(".gitkeep");
    std::fs::write(&keep, "").map_err(Error::io(&keep))?;
    let mut table = cx.repo.table(kind)?;
    table.upsert(name, &cx.repo.table_uri(kind, name), "");
    table.save()?;
    Ok(OpOutcome::new(format!("Create {} library {name}", kind.label()), vec![dir, table.path().to_path_buf()]))
}

pub fn rename_library(cx: &Ctx, kind: Kind, old: &str, new: &str) -> Result<OpOutcome> {
    fsutil::validate_library_name(new)?;
    cx.require_editable_lib(kind, old)?;
    let from = cx.repo.library_dir(kind, old);
    let to = cx.repo.library_dir(kind, new);
    if cx.index.library(kind, new).is_some() || to.exists() {
        return Err(Error::Conflict(format!("{} library {new} already exists", kind.label())));
    }
    std::fs::rename(&from, &to).map_err(Error::io(&from))?;
    let mut table = cx.repo.table(kind)?;
    if !table.rename(old, new, &cx.repo.table_uri(kind, new)) {
        table.upsert(new, &cx.repo.table_uri(kind, new), "");
    }
    table.save()?;
    let mut touched = vec![from, to.clone(), table.path().to_path_buf()];
    if kind == Kind::Footprint {
        // Move the library's model folder and repoint its footprints' model paths.
        let (mfrom, mto) = (cx.repo.model_lib_dir(old), cx.repo.model_lib_dir(new));
        if mfrom.is_dir() && !mto.exists() {
            std::fs::rename(&mfrom, &mto).map_err(Error::io(&mfrom))?;
            // Any footprint may use these models (e.g. one moved to another library), so
            // check them all; the renamed library's own files now live under `to`.
            let (old_prefix, new_prefix) = (cx.repo.model_uri(old, ""), cx.repo.model_uri(new, ""));
            for fp in cx.index.footprints.iter().filter(|f| f.info.models.iter().any(|m| m.starts_with(&old_prefix))) {
                let path = if fp.lib == old {
                    to.join(fsutil::file_name(&cx.repo.root().join(&fp.path)))
                } else {
                    cx.repo.root().join(&fp.path)
                };
                let mut doc = fsutil::read_doc(&path)?;
                if footprint::map_models(&mut doc, |m| {
                    m.strip_prefix(&old_prefix).map(|rest| format!("{new_prefix}{rest}"))
                }) {
                    fsutil::write_doc(&path, &doc)?;
                    touched.push(path);
                }
            }
            touched.extend([mfrom, mto]);
        }
        let names: Vec<String> =
            cx.index.footprints.iter().filter(|f| f.lib == old).map(|f| f.info.name.clone()).collect();
        for n in names {
            touched.extend(retarget_footprint_refs(cx, &format!("{old}:{n}"), &format!("{new}:{n}"))?);
        }
    }
    Ok(OpOutcome::new(format!("Rename {} library {old} to {new}", kind.label()), touched))
}

pub fn delete_library(cx: &Ctx, kind: Kind, name: &str) -> Result<OpOutcome> {
    let lib =
        cx.index.library(kind, name).ok_or_else(|| Error::NotFound(format!("{} library {name}", kind.label())))?;
    if lib.item_count > 0 {
        return Err(Error::Conflict(format!(
            "{name} still contains {} items; delete or move them first",
            lib.item_count
        )));
    }
    let dir = cx.repo.root().join(&lib.path);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).map_err(Error::io(&dir))?;
    } else if dir.is_file() {
        std::fs::remove_file(&dir).map_err(Error::io(&dir))?;
    }
    let mut table = cx.repo.table(kind)?;
    table.remove(name);
    table.save()?;
    let mut touched = vec![dir, table.path().to_path_buf()];
    if kind == Kind::Footprint {
        let models = cx.repo.model_lib_dir(name);
        if models.is_dir() && fsutil::list_dir(&models)?.is_empty() {
            std::fs::remove_dir(&models).map_err(Error::io(&models))?;
            touched.push(models);
        }
    }
    Ok(OpOutcome::new(format!("Delete {} library {name}", kind.label()), touched))
}

/// Make the repo tables list exactly the library folders that exist.
pub fn sync_tables(cx: &Ctx) -> Result<OpOutcome> {
    let mut touched = Vec::new();
    let mut changes = 0;
    for kind in [Kind::Symbol, Kind::Footprint] {
        let mut table = cx.repo.table(kind)?;
        let mut changed = false;
        for lib in cx.index.libraries.iter().filter(|l| l.kind == kind) {
            let uri = match lib.format {
                LibFormat::SingleFile => format!("${{{}}}/{}", crate::PATH_VAR, lib.path),
                _ => cx.repo.table_uri(kind, &lib.name),
            };
            changed |= table.upsert(&lib.name, &uri, "");
        }
        for e in table.entries() {
            if cx.index.library(kind, &e.name).is_none() {
                changed |= table.remove(&e.name);
            }
        }
        if changed {
            table.save()?;
            touched.push(table.path().to_path_buf());
            changes += 1;
        }
    }
    Ok(OpOutcome::new(
        if changes > 0 { "Sync library tables".into() } else { "Library tables already in sync".into() },
        touched,
    ))
}

/// Split a single-file symbol library into a symdir (one file per symbol).
pub fn convert_to_symdir(cx: &Ctx, lib: &str) -> Result<OpOutcome> {
    let entry = cx.index.library(Kind::Symbol, lib).ok_or_else(|| Error::NotFound(format!("symbol library {lib}")))?;
    if entry.format != LibFormat::SingleFile {
        return Err(Error::Invalid(format!("{lib} is already a symdir")));
    }
    let single = cx.repo.root().join(&entry.path);
    let dir = cx.repo.library_dir(Kind::Symbol, lib);
    if dir.exists() {
        return Err(Error::Conflict(format!("{} already exists", cx.repo.rel(&dir))));
    }
    let doc = fsutil::read_doc(&single)?;
    let names: Vec<String> = symbol::symbols(&doc).map(symbol::name).collect();
    for n in &names {
        fsutil::write_doc(
            &dir.join(format!("{}{SYMLIB_SUFFIX}", fsutil::file_stem_for(n))),
            &symbol::extract(&doc, n)?,
        )?;
    }
    if names.is_empty() {
        std::fs::create_dir_all(&dir).map_err(Error::io(&dir))?;
        std::fs::write(dir.join(".gitkeep"), "").map_err(Error::io(&dir))?;
    }
    std::fs::remove_file(&single).map_err(Error::io(&single))?;
    let mut table = cx.repo.table(Kind::Symbol)?;
    table.upsert(lib, &cx.repo.table_uri(Kind::Symbol, lib), "");
    table.save()?;
    Ok(OpOutcome::new(
        format!("Convert symbol library {lib} to a symdir ({} symbols)", names.len()),
        vec![single, dir, table.path().to_path_buf()],
    ))
}

// ---------------------------------------------------------------- items

fn set_uid(kind: Kind, doc: &mut Document, uid: &str) -> Result<()> {
    match kind {
        Kind::Symbol => symbol::set_property(symbol::single_mut(doc)?, UID_PROPERTY, uid),
        Kind::Footprint => footprint::set_property(doc, UID_PROPERTY, uid),
    }
    Ok(())
}

fn rename_doc(kind: Kind, doc: &mut Document, new: &str) -> Result<()> {
    match kind {
        Kind::Symbol => symbol::rename(symbol::single_mut(doc)?, new),
        Kind::Footprint => footprint::rename(doc, new),
    }
    Ok(())
}

fn load_item(cx: &Ctx, kind: Kind, lib: &str, name: &str) -> Result<Document> {
    match kind {
        Kind::Symbol => cx.symbol_doc(lib, name),
        Kind::Footprint => fsutil::read_doc(&cx.require_item(kind, lib, name)?),
    }
}

/// Copy a symbol's `extends` ancestors into `dst_lib` when they are missing there.
fn ensure_parents(
    cx: &Ctx,
    src_lib: &str,
    name: &str,
    dst_lib: &str,
    touched: &mut Vec<PathBuf>,
    seen: &mut Vec<String>,
) -> Result<()> {
    let Some(parent) = cx.index.symbol(src_lib, name).and_then(|s| s.info.extends.clone()) else { return Ok(()) };
    if cx.index.symbol(dst_lib, &parent).is_some() || seen.contains(&parent) {
        return Ok(());
    }
    if cx.index.symbol(src_lib, &parent).is_none() {
        return Err(Error::NotFound(format!("parent symbol {src_lib}:{parent} of {name}")));
    }
    seen.push(parent.clone());
    ensure_parents(cx, src_lib, &parent, dst_lib, touched, seen)?;
    let path = cx.require_free(Kind::Symbol, dst_lib, &parent)?;
    let mut doc = cx.symbol_doc(src_lib, &parent)?;
    set_uid(Kind::Symbol, &mut doc, &new_uid())?;
    fsutil::write_doc(&path, &doc)?;
    touched.push(path);
    Ok(())
}

/// Copy an item (new identity). Derived symbols bring missing ancestors along.
pub fn copy_item(
    cx: &Ctx,
    kind: Kind,
    lib: &str,
    name: &str,
    dst_lib: &str,
    new_name: Option<&str>,
) -> Result<OpOutcome> {
    let new_name = normalize_name(kind, new_name.unwrap_or(name));
    let new_name = new_name.as_str();
    fsutil::validate_name(new_name, kind.label())?;
    cx.require_editable_lib(kind, dst_lib)?;
    let dest = cx.require_free(kind, dst_lib, new_name)?;
    let mut doc = load_item(cx, kind, lib, name)?;
    let mut touched = Vec::new();
    if kind == Kind::Symbol {
        ensure_parents(cx, lib, name, dst_lib, &mut touched, &mut Vec::new())?;
    }
    if new_name != name {
        rename_doc(kind, &mut doc, new_name)?;
    }
    set_uid(kind, &mut doc, &new_uid())?;
    let mut out = OpOutcome::new(String::new(), Vec::new());
    if kind == Kind::Footprint {
        // The copy gets its own copies of the models, bound to its new name.
        bind_doc_models(cx, None, &mut doc, dst_lib, new_name, false, &mut out, &mut Vec::new())?;
    }
    fsutil::write_doc(&dest, &doc)?;
    touched.push(dest);
    let extra = if kind == Kind::Symbol && touched.len() > 1 {
        format!(" (with {} parent symbol(s))", touched.len() - 1)
    } else {
        String::new()
    };
    out.message = format!("Copy {} {lib}:{name} to {dst_lib}:{new_name}{extra}", kind.label());
    out.touched.extend(touched);
    Ok(out)
}

/// Symbol names never contain whitespace (see [`fsutil::normalize_symbol_name`]).
pub fn normalize_name(kind: Kind, name: &str) -> String {
    match kind {
        Kind::Symbol => fsutil::normalize_symbol_name(name),
        Kind::Footprint => name.to_string(),
    }
}

/// Rename an item in place, keeping its identity.
pub fn rename_item(cx: &Ctx, kind: Kind, lib: &str, old: &str, new: &str) -> Result<OpOutcome> {
    let new = normalize_name(kind, new);
    let new = new.as_str();
    fsutil::validate_name(new, kind.label())?;
    cx.require_editable_lib(kind, lib)?;
    let src = cx.require_item(kind, lib, old)?;
    let dest = cx.require_free(kind, lib, new)?;
    let mut doc = fsutil::read_doc(&src)?;
    rename_doc(kind, &mut doc, new)?;
    let mut out = OpOutcome::new(format!("Rename {} {lib}:{old} to {lib}:{new}", kind.label()), Vec::new());
    let mut sources = Vec::new();
    if kind == Kind::Footprint {
        bind_doc_models(cx, None, &mut doc, lib, new, false, &mut out, &mut sources)?;
    }
    fsutil::write_doc(&dest, &doc)?;
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    remove_unused_models(cx, sources, &mut out)?;
    let mut touched = std::mem::take(&mut out.touched);
    touched.extend([src, dest]);
    match kind {
        Kind::Symbol => {
            for child in cx.index.children_of(lib, old) {
                let p = cx.repo.root().join(&child.path);
                let mut d = fsutil::read_doc(&p)?;
                symbol::set_extends(symbol::single_mut(&mut d)?, new);
                fsutil::write_doc(&p, &d)?;
                touched.push(p);
            }
        }
        Kind::Footprint => {
            touched.extend(retarget_footprint_refs(cx, &format!("{lib}:{old}"), &format!("{lib}:{new}"))?)
        }
    }
    out.touched = touched;
    Ok(out)
}

/// Move an item to another library, keeping its identity.
pub fn move_item(cx: &Ctx, kind: Kind, lib: &str, name: &str, dst_lib: &str) -> Result<OpOutcome> {
    if lib == dst_lib {
        return Err(Error::Invalid("source and destination library are the same".into()));
    }
    cx.require_editable_lib(kind, lib)?;
    cx.require_editable_lib(kind, dst_lib)?;
    let src = cx.require_item(kind, lib, name)?;
    let dest = cx.require_free(kind, dst_lib, name)?;
    if kind == Kind::Symbol {
        let children = cx.index.children_of(lib, name);
        if !children.is_empty() {
            return Err(Error::Conflict(format!(
                "{} symbol(s) in {lib} derive from {name}; move them first",
                children.len()
            )));
        }
        if let Some(parent) = cx.index.symbol(lib, name).and_then(|s| s.info.extends.clone())
            && cx.index.symbol(dst_lib, &parent).is_none()
        {
            return Err(Error::Conflict(format!(
                "{name} derives from {parent}, which is not in {dst_lib}; copy or move {parent} there first"
            )));
        }
    }
    let mut doc = fsutil::read_doc(&src)?;
    let mut out = OpOutcome::new(format!("Move {} {lib}:{name} to {dst_lib}", kind.label()), Vec::new());
    let mut sources = Vec::new();
    if kind == Kind::Footprint {
        bind_doc_models(cx, None, &mut doc, dst_lib, name, false, &mut out, &mut sources)?;
    }
    fsutil::write_doc(&dest, &doc)?;
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    remove_unused_models(cx, sources, &mut out)?;
    out.touched.extend([src, dest]);
    if kind == Kind::Footprint {
        out.touched.extend(retarget_footprint_refs(cx, &format!("{lib}:{name}"), &format!("{dst_lib}:{name}"))?);
    }
    Ok(out)
}

pub fn delete_item(cx: &Ctx, kind: Kind, lib: &str, name: &str) -> Result<OpOutcome> {
    cx.require_editable_lib(kind, lib)?;
    let src = cx.require_item(kind, lib, name)?;
    if kind == Kind::Symbol {
        let children = cx.index.children_of(lib, name);
        if !children.is_empty() {
            let names: Vec<&str> = children.iter().map(|c| c.info.name.as_str()).collect();
            return Err(Error::Conflict(format!("{} derive(s) from {name}; delete them first", names.join(", "))));
        }
    }
    let uid = match kind {
        Kind::Symbol => cx.index.symbol(lib, name).and_then(|s| s.info.uid.clone()),
        Kind::Footprint => cx.index.footprint(lib, name).and_then(|f| f.info.uid.clone()),
    };
    if let Some(uid) = uid {
        let users = cx.index.parts_using(&uid);
        if !users.is_empty() {
            let mpns: Vec<&str> = users.iter().take(5).map(|p| p.part.mpn.as_str()).collect();
            let more = if users.len() > 5 { format!(" and {} more", users.len() - 5) } else { String::new() };
            return Err(Error::Conflict(format!(
                "{} part(s) use {lib}:{name} ({}{more}); point them at another {} first",
                users.len(),
                mpns.join(", "),
                kind.label()
            )));
        }
    }
    // A footprint's bound models go with it (unless another footprint still uses them).
    let models: Vec<PathBuf> = match kind {
        Kind::Footprint => cx
            .index
            .footprint(lib, name)
            .map(|f| f.model_status.iter().filter_map(|m| m.resolved.as_ref().map(PathBuf::from)).collect())
            .unwrap_or_default(),
        Kind::Symbol => Vec::new(),
    };
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    let mut out = OpOutcome::new(format!("Delete {} {lib}:{name}", kind.label()), vec![src]);
    remove_unused_models(cx, models, &mut out)?;
    Ok(out)
}

// ---------------------------------------------------------------- parts

/// Write the default registry files into the repo (only missing ones).
pub fn init_registry(cx: &Ctx) -> Result<OpOutcome> {
    let written = crate::registry::Registry::write_defaults(cx.repo.root())?;
    let msg = if written.is_empty() {
        "Registry files already present".into()
    } else {
        "Add the default parameter registry".into()
    };
    Ok(OpOutcome::new(msg, written))
}

/// Create or update a part from editor input. Refuses to save while there are errors.
pub fn save_part(cx: &Ctx, input: &crate::parts::PartInput) -> Result<OpOutcome> {
    use crate::index::Severity;
    use crate::parts;
    let reg = &cx.index.registry;
    let existing = match input.id.as_deref().filter(|s| !s.is_empty()) {
        Some(id) => Some(cx.index.part(id).ok_or_else(|| Error::NotFound(format!("part {id}")))?),
        None => None,
    };
    let crate::index::PartEntry { part, issues, .. } = parts::evaluate(cx.index, input);
    let errors: Vec<String> = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| format!("{}: {}", i.field, i.message))
        .collect();
    if !errors.is_empty() {
        return Err(Error::Invalid(errors.join("; ")));
    }
    let root = cx.repo.root();
    let new_path = parts::part_path(root, &part.part_type, &part.mpn);
    let old_path = existing.map(|e| root.join(&e.path));
    // Same file modulo case and separator style (index paths use '/', joins use '\' on Windows).
    let norm = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    let same_file = |a: &std::path::Path, b: &std::path::Path| norm(a) == norm(b);
    if new_path.exists() && !old_path.as_deref().is_some_and(|o| same_file(o, &new_path)) {
        return Err(Error::Conflict(format!("{} already exists", cx.repo.rel(&new_path))));
    }
    let old_text = old_path.as_deref().map(fsutil::read).transpose()?;
    let text = parts::to_toml(&part, old_text.as_deref(), &parts::hints(reg, cx.index, &part));
    let mut touched = vec![new_path.clone()];
    if let Some(old) = &old_path {
        let slash = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
        if slash(old) != slash(&new_path) {
            // Rename first (handles case-only renames on case-insensitive file systems).
            std::fs::create_dir_all(new_path.parent().expect("part path has a parent"))
                .map_err(Error::io(&new_path))?;
            std::fs::rename(old, &new_path).map_err(Error::io(old))?;
            touched.push(old.clone());
        }
    }
    fsutil::write_atomic(&new_path, &text)?;
    let mut out = match existing {
        None => OpOutcome::new(format!("Create part {}", part.mpn), touched),
        Some(e) if e.part.mpn != part.mpn => {
            let mut o = OpOutcome::new(format!("Rename part {} to {}", e.part.mpn, part.mpn), touched);
            o.warnings.push(format!(
                "KiCad links placed parts by name: schematics that use {} must be relinked (run the schematic check)",
                e.part.mpn
            ));
            o
        }
        Some(_) => OpOutcome::new(format!("Update part {}", part.mpn), touched),
    };
    out.warnings.extend(issues.into_iter().filter(|i| i.severity == Severity::Warning).map(|i| i.message));
    Ok(out)
}

pub fn delete_part(cx: &Ctx, id: &str) -> Result<OpOutcome> {
    let p = cx.index.part(id).ok_or_else(|| Error::NotFound(format!("part {id}")))?;
    let path = cx.repo.root().join(&p.path);
    std::fs::remove_file(&path).map_err(Error::io(&path))?;
    let mut out = OpOutcome::new(format!("Delete part {}", p.part.mpn), vec![path]);
    out.warnings
        .push("Placed copies in schematics keep their fields but can no longer be updated from the library".into());
    Ok(out)
}

/// Give every item without an id (optionally only in one library) a fresh id.
pub fn assign_uids(cx: &Ctx, only: Option<(Kind, &str)>) -> Result<OpOutcome> {
    let mut touched = Vec::new();
    let in_scope = |k: Kind, l: &str| only.is_none_or(|(ok, ol)| ok == k && ol == l);
    let mut todo: Vec<(Kind, String, String)> = Vec::new();
    for s in cx.index.symbols.iter().filter(|s| s.info.uid.is_none() && in_scope(Kind::Symbol, &s.lib)) {
        todo.push((Kind::Symbol, s.lib.clone(), s.info.name.clone()));
    }
    for f in cx.index.footprints.iter().filter(|f| f.info.uid.is_none() && in_scope(Kind::Footprint, &f.lib)) {
        todo.push((Kind::Footprint, f.lib.clone(), f.info.name.clone()));
    }
    for (kind, lib, name) in todo {
        if cx.index.library(kind, &lib).is_some_and(|l| l.format == LibFormat::SingleFile) {
            continue;
        }
        let path = cx.require_item(kind, &lib, &name)?;
        let mut doc = fsutil::read_doc(&path)?;
        set_uid(kind, &mut doc, &new_uid())?;
        fsutil::write_doc(&path, &doc)?;
        touched.push(path);
    }
    Ok(OpOutcome::new(format!("Assign ids to {} item(s)", touched.len()), touched))
}

/// Replace an item's id, e.g. after it was duplicated outside KiCatalog.
pub fn regenerate_uid(cx: &Ctx, kind: Kind, lib: &str, name: &str) -> Result<OpOutcome> {
    cx.require_editable_lib(kind, lib)?;
    let path = cx.require_item(kind, lib, name)?;
    let mut doc = fsutil::read_doc(&path)?;
    set_uid(kind, &mut doc, &new_uid())?;
    fsutil::write_doc(&path, &doc)?;
    Ok(OpOutcome::new(format!("New id for {} {lib}:{name}", kind.label()), vec![path]))
}

/// Point symbols' default Footprint property from `old` ("Lib:Name") to `new`.
fn retarget_footprint_refs(cx: &Ctx, old: &str, new: &str) -> Result<Vec<PathBuf>> {
    let mut touched = Vec::new();
    let (ol, on) = old.split_once(':').unwrap_or_default();
    for s in cx.index.symbols_using_footprint(ol, on) {
        let path = cx.repo.root().join(&s.path);
        let mut doc = fsutil::read_doc(&path)?;
        let Some(sym) = symbol::find_mut(&mut doc, &s.info.name) else { continue };
        symbol::set_property(sym, "Footprint", new);
        fsutil::write_doc(&path, &doc)?;
        touched.push(path);
    }
    Ok(touched)
}

// ---------------------------------------------------------------- stock import


/// Import a stock symbol (and its missing ancestors). Names with whitespace are imported
/// with underscores instead, and `extends` links are adjusted to match.
pub fn import_symbol(cx: &Ctx, stock: &Stock, lib: &str, name: &str, dst_lib: &str) -> Result<OpOutcome> {
    cx.require_editable_lib(Kind::Symbol, dst_lib)?;
    let chain = stock.symbol_files(lib, name)?;
    let target = fsutil::normalize_symbol_name(name);
    cx.require_free(Kind::Symbol, dst_lib, &target)?;
    let mut touched = Vec::new();
    let mut renamed = Vec::new();
    // Ancestors first; skip ones the destination already has.
    for (n, mut doc) in chain.into_iter().rev() {
        let new_name = fsutil::normalize_symbol_name(&n);
        if n != name && cx.index.symbol(dst_lib, &new_name).is_some() {
            continue;
        }
        let path = cx.require_free(Kind::Symbol, dst_lib, &new_name)?;
        let sym = symbol::single_mut(&mut doc)?;
        if new_name != n {
            symbol::rename(sym, &new_name);
            renamed.push(format!("{n} -> {new_name}"));
        }
        if let Some(parent) = symbol::info(sym).extends {
            let p = fsutil::normalize_symbol_name(&parent);
            if p != parent {
                symbol::set_extends(sym, &p);
            }
        }
        set_uid(Kind::Symbol, &mut doc, &new_uid())?;
        fsutil::write_doc(&path, &doc)?;
        touched.push(path);
    }
    let extra =
        if touched.len() > 1 { format!(" (with {} parent symbol(s))", touched.len() - 1) } else { String::new() };
    let mut out = OpOutcome::new(format!("Import symbol {lib}:{name} into {dst_lib}{extra}"), touched);
    if !renamed.is_empty() {
        out.warnings.push(format!("Spaces in symbol names were replaced: {}", renamed.join(", ")));
    }
    Ok(out)
}

pub fn import_footprint(
    cx: &Ctx,
    stock: &Stock,
    lib: &str,
    name: &str,
    dst_lib: &str,
    copy_models: bool,
) -> Result<OpOutcome> {
    cx.require_editable_lib(Kind::Footprint, dst_lib)?;
    let dest = cx.require_free(Kind::Footprint, dst_lib, name)?;
    let src = stock.footprint_path(lib, name)?;
    let mut out = OpOutcome::new(format!("Import footprint {lib}:{name} into {dst_lib}"), Vec::new());
    let text = match cx.kicad_cli {
        Some(cli) => crate::kicad::normalize_footprint(cli, name, &fsutil::read(&src)?)?,
        None => {
            out.warnings.push("kicad-cli not found: KiCad will reformat this footprint on its first save".into());
            fsutil::read(&src)?
        }
    };
    let mut doc = kicad_sexpr::Document::parse(&text).map_err(|source| Error::Parse { path: src.clone(), source })?;
    set_uid(Kind::Footprint, &mut doc, &new_uid())?;
    if copy_models {
        bind_doc_models(cx, stock.model_dir.as_deref(), &mut doc, dst_lib, name, true, &mut out, &mut Vec::new())?;
    } else if doc.root.find("model").is_some() {
        out.warnings.push("3D models still point into the KiCad installation".into());
    }
    fsutil::write_doc(&dest, &doc)?;
    out.touched.push(dest);
    Ok(out)
}

/// One stock item to import.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct StockRef {
    pub lib: String,
    pub name: String,
}

/// Import several stock items into one library as a single operation (one commit). Items
/// that cannot be imported (for example because the name is taken) are skipped with a
/// warning; the operation fails only if nothing could be imported.
pub fn import_batch(
    cx: &Ctx,
    stock: &Stock,
    kind: Kind,
    items: &[StockRef],
    dst_lib: &str,
    copy_models: bool,
) -> Result<OpOutcome> {
    if items.is_empty() {
        return Err(Error::Invalid("nothing selected to import".into()));
    }
    let mut out = OpOutcome::new(String::new(), Vec::new());
    let mut done = Vec::new();
    let mut skipped = Vec::new();
    let mut fresh: Option<Index> = None;
    for it in items {
        // Each import sees the previous ones (shared parents, name clashes).
        let index = fresh.as_ref().unwrap_or(cx.index);
        let c = Ctx { repo: cx.repo, index, kicad_cli: cx.kicad_cli };
        let res = match kind {
            Kind::Symbol => import_symbol(&c, stock, &it.lib, &it.name, dst_lib),
            Kind::Footprint => import_footprint(&c, stock, &it.lib, &it.name, dst_lib, copy_models),
        };
        match res {
            Ok(o) => {
                out.touched.extend(o.touched);
                out.warnings.extend(o.warnings.into_iter().map(|w| format!("{}: {w}", it.name)));
                done.push(o.message);
                fresh = Some(Index::build(cx.repo, stock.model_dir.as_deref())?);
            }
            Err(e) => skipped.push(format!("Skipped {}:{}: {e}", it.lib, it.name)),
        }
    }
    if done.is_empty() {
        return Err(Error::Conflict(skipped.join("; ")));
    }
    if done.len() == 1 {
        out.message = done.remove(0);
    } else {
        out.message = format!("Import {} {}s into {dst_lib}", done.len(), kind.label());
        out.details = done;
    }
    out.warnings.extend(skipped);
    Ok(out)
}

/// Rename every symbol whose name contains whitespace (spaces become underscores).
pub fn normalize_symbol_names(cx: &Ctx) -> Result<OpOutcome> {
    let todo: Vec<(String, String)> = cx
        .index
        .symbols
        .iter()
        .filter(|s| s.info.name.chars().any(char::is_whitespace))
        .filter(|s| cx.index.library(Kind::Symbol, &s.lib).is_some_and(|l| l.format != LibFormat::SingleFile))
        .map(|s| (s.lib.clone(), s.info.name.clone()))
        .collect();
    let mut out = OpOutcome::new(String::new(), Vec::new());
    let mut fresh: Option<Index> = None;
    for (lib, name) in &todo {
        let index = fresh.as_ref().unwrap_or(cx.index);
        let c = Ctx { repo: cx.repo, index, kicad_cli: cx.kicad_cli };
        match rename_item(&c, Kind::Symbol, lib, name, name) {
            Ok(o) => {
                out.touched.extend(o.touched);
                out.details.push(o.message);
                fresh = Some(Index::build(cx.repo, None)?);
            }
            Err(e) => out.warnings.push(format!("{lib}:{name}: {e}")),
        }
    }
    out.message = format!("Replace spaces in {} symbol name(s)", out.details.len());
    Ok(out)
}

// ---------------------------------------------------------------- 3D models

/// Bind a footprint's 3D models to it, KiCatalog's stand-in for embedding: each model is
/// stored as `models/<lib>.3dshapes/<name>.<ext>` (see [`LibraryRepo::bound_model_uris`]).
///
/// Models already in the repo are copied to their bound place; the files they came from are
/// added to `sources`, to be passed to [`remove_unused_models`] once the footprint is
/// written. Models outside the repo (KiCad's stock models, absolute paths) are copied in
/// only with `embed_external`; otherwise they keep pointing outside, as reported by the
/// health check. Returns true if any model path changed.
#[allow(clippy::too_many_arguments)]
fn bind_doc_models(
    cx: &Ctx,
    stock_models: Option<&Path>,
    doc: &mut Document,
    lib: &str,
    name: &str,
    embed_external: bool,
    out: &mut OpOutcome,
    sources: &mut Vec<PathBuf>,
) -> Result<bool> {
    let current = footprint::info(doc).models;
    let targets = cx.repo.bound_model_uris(lib, name, &current);
    let mut new_paths: Vec<Option<String>> = vec![None; current.len()];
    for (i, (m, target_uri)) in current.iter().zip(&targets).enumerate() {
        if m == target_uri {
            continue;
        }
        let target = cx.repo.resolve_var_path(target_uri).expect("bound model uris use the repo variable");
        let Some(src) = resolve_model_path(cx.repo, stock_models, m).filter(|p| p.is_file()) else {
            out.warnings.push(format!("3D model not found: {m}"));
            continue;
        };
        let in_repo = src.starts_with(cx.repo.root());
        if !in_repo && !embed_external {
            continue;
        }
        let parent = target.parent().expect("model path has a folder");
        std::fs::create_dir_all(parent).map_err(Error::io(parent))?;
        if fsutil::path_key(&src) == fsutil::path_key(&target) {
            // Only the letter case differs.
            std::fs::rename(&src, &target).map_err(Error::io(&src))?;
        } else {
            if target.exists() {
                let same = std::fs::read(&src).ok() == std::fs::read(&target).ok();
                if !same {
                    return Err(Error::Conflict(format!(
                        "{} already exists with different content; move or delete it first",
                        cx.repo.rel(&target)
                    )));
                }
            } else {
                std::fs::copy(&src, &target).map_err(Error::io(&target))?;
            }
            if in_repo {
                sources.push(src);
            }
        }
        out.touched.push(target);
        new_paths[i] = Some(target_uri.clone());
    }
    let mut i = 0;
    Ok(footprint::map_models(doc, |_| {
        let p = new_paths.get(i).cloned().flatten();
        i += 1;
        p
    }))
}

/// Delete model files in the repo's models folder that no footprint references any more.
fn remove_unused_models(cx: &Ctx, candidates: Vec<PathBuf>, out: &mut OpOutcome) -> Result<()> {
    let models_dir = fsutil::path_key(&cx.repo.models_dir());
    let candidates: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|p| p.is_file() && fsutil::path_key(p).starts_with(&format!("{models_dir}/")))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let index = Index::build(cx.repo, None)?;
    let used: std::collections::HashSet<String> = index
        .footprints
        .iter()
        .flat_map(|f| f.model_status.iter())
        .filter_map(|m| m.resolved.as_deref())
        .map(|r| fsutil::path_key(Path::new(r)))
        .collect();
    for p in candidates {
        if used.contains(&fsutil::path_key(&p)) {
            continue;
        }
        std::fs::remove_file(&p).map_err(Error::io(&p))?;
        if let Some(dir) = p.parent()
            && fsutil::list_dir(dir).is_ok_and(|v| v.is_empty())
        {
            std::fs::remove_dir(dir).ok();
        }
        out.touched.push(p);
    }
    Ok(())
}

/// Bind 3D models to their footprints: copy models from KiCad's installation (or anywhere
/// else outside the repo) into the repo, and move repo models to the file named after their
/// footprint. With `only`, just that footprint (lib, name).
pub fn bind_models(cx: &Ctx, stock: &Stock, only: Option<(&str, &str)>) -> Result<OpOutcome> {
    let mut out = OpOutcome::new(String::new(), Vec::new());
    let mut sources = Vec::new();
    let mut changed = 0;
    let targets: Vec<(String, String)> = match only {
        Some((lib, name)) => {
            cx.require_item(Kind::Footprint, lib, name)?;
            vec![(lib.to_string(), name.to_string())]
        }
        None => cx.index.footprints.iter().map(|f| (f.lib.clone(), f.info.name.clone())).collect(),
    };
    for (lib, name) in &targets {
        let path = cx.require_item(Kind::Footprint, lib, name)?;
        let mut doc = fsutil::read_doc(&path)?;
        if bind_doc_models(cx, stock.model_dir.as_deref(), &mut doc, lib, name, true, &mut out, &mut sources)? {
            fsutil::write_doc(&path, &doc)?;
            out.touched.push(path);
            changed += 1;
        }
    }
    remove_unused_models(cx, sources, &mut out)?;
    out.message = match only {
        Some((lib, name)) => format!("Bind 3D models of {lib}:{name} to the footprint"),
        None => format!("Bind 3D models to their footprints ({changed} footprint(s))"),
    };
    Ok(out)
}
