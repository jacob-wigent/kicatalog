//! File-manager operations on the library repo.
//!
//! Every operation validates against a fresh [`Index`], changes files, and returns the
//! paths it touched plus a commit message. The caller rebuilds the index and commits.

use std::path::PathBuf;

use kicad_sexpr::Document;
use serde::Serialize;

use crate::index::{Index, LibFormat, strip_stock_model_var};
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
}

impl OpOutcome {
    fn new(message: String, touched: Vec<PathBuf>) -> OpOutcome {
        OpOutcome { message, touched, warnings: Vec::new() }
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
    let new_name = new_name.unwrap_or(name);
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
    fsutil::write_doc(&dest, &doc)?;
    touched.push(dest);
    let extra =
        if touched.len() > 1 { format!(" (with {} parent symbol(s))", touched.len() - 1) } else { String::new() };
    Ok(OpOutcome::new(format!("Copy {} {lib}:{name} to {dst_lib}:{new_name}{extra}", kind.label()), touched))
}

/// Rename an item in place, keeping its identity.
pub fn rename_item(cx: &Ctx, kind: Kind, lib: &str, old: &str, new: &str) -> Result<OpOutcome> {
    fsutil::validate_name(new, kind.label())?;
    cx.require_editable_lib(kind, lib)?;
    let src = cx.require_item(kind, lib, old)?;
    let dest = cx.require_free(kind, lib, new)?;
    let mut doc = fsutil::read_doc(&src)?;
    rename_doc(kind, &mut doc, new)?;
    fsutil::write_doc(&dest, &doc)?;
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    let mut touched = vec![src, dest];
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
    Ok(OpOutcome::new(format!("Rename {} {lib}:{old} to {lib}:{new}", kind.label()), touched))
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
    let doc = fsutil::read_doc(&src)?;
    fsutil::write_doc(&dest, &doc)?;
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    let mut touched = vec![src, dest];
    if kind == Kind::Footprint {
        touched.extend(retarget_footprint_refs(cx, &format!("{lib}:{name}"), &format!("{dst_lib}:{name}"))?);
    }
    Ok(OpOutcome::new(format!("Move {} {lib}:{name} to {dst_lib}", kind.label()), touched))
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
    std::fs::remove_file(&src).map_err(Error::io(&src))?;
    Ok(OpOutcome::new(format!("Delete {} {lib}:{name}", kind.label()), vec![src]))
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

pub fn import_symbol(cx: &Ctx, stock: &Stock, lib: &str, name: &str, dst_lib: &str) -> Result<OpOutcome> {
    cx.require_editable_lib(Kind::Symbol, dst_lib)?;
    let chain = stock.symbol_files(lib, name)?;
    cx.require_free(Kind::Symbol, dst_lib, name)?;
    let mut touched = Vec::new();
    // Ancestors first; skip ones the destination already has.
    for (n, doc) in chain.into_iter().rev() {
        if n != name && cx.index.symbol(dst_lib, &n).is_some() {
            continue;
        }
        let path = cx.require_free(Kind::Symbol, dst_lib, &n)?;
        let mut doc = doc;
        set_uid(Kind::Symbol, &mut doc, &new_uid())?;
        fsutil::write_doc(&path, &doc)?;
        touched.push(path);
    }
    let extra =
        if touched.len() > 1 { format!(" (with {} parent symbol(s))", touched.len() - 1) } else { String::new() };
    Ok(OpOutcome::new(format!("Import symbol {lib}:{name} into {dst_lib}{extra}"), touched))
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
        copy_stock_models(cx, stock, &mut doc, dst_lib, &mut out)?;
    }
    if !copy_models && doc.root.find("model").is_some() {
        out.warnings.push("3D models still point into the KiCad installation".into());
    }
    fsutil::write_doc(&dest, &doc)?;
    out.touched.push(dest);
    Ok(out)
}

/// Copy a repo footprint's stock 3D models into the repo and repoint its model paths.
pub fn copy_models(cx: &Ctx, stock: &Stock, lib: &str, name: &str) -> Result<OpOutcome> {
    cx.require_editable_lib(Kind::Footprint, lib)?;
    let path = cx.require_item(Kind::Footprint, lib, name)?;
    let mut doc = fsutil::read_doc(&path)?;
    let mut out = OpOutcome::new(format!("Copy 3D models of {lib}:{name} into the library"), Vec::new());
    if copy_stock_models(cx, stock, &mut doc, lib, &mut out)? {
        fsutil::write_doc(&path, &doc)?;
        out.touched.push(path);
    }
    Ok(out)
}

/// Returns true if any model path in `doc` was changed.
fn copy_stock_models(cx: &Ctx, stock: &Stock, doc: &mut Document, dst_lib: &str, out: &mut OpOutcome) -> Result<bool> {
    let model_dir = stock.model_dir.clone();
    let target_dir = cx.repo.model_lib_dir(dst_lib);
    let mut copied = Vec::new();
    let mut warnings = Vec::new();
    let mut err = None;
    let changed = footprint::map_models(doc, |m| {
        let rest = strip_stock_model_var(m)?;
        let Some(src) = model_dir.as_ref().map(|d| d.join(rest)).filter(|p| p.is_file()) else {
            warnings.push(format!("3D model not found in the KiCad installation: {m}"));
            return None;
        };
        let file = fsutil::file_name(&src);
        let dest = target_dir.join(&file);
        if !dest.exists() {
            if let Err(e) = std::fs::create_dir_all(&target_dir).and_then(|_| std::fs::copy(&src, &dest)) {
                err = Some(Error::Io { path: dest.clone(), source: e });
                return None;
            }
            copied.push(dest);
        }
        Some(cx.repo.model_uri(dst_lib, &file))
    });
    if let Some(e) = err {
        return Err(e);
    }
    out.touched.extend(copied);
    out.warnings.extend(warnings);
    Ok(changed)
}
