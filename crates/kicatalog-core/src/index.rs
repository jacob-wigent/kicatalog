//! In-memory index of a library repo, rebuilt from disk on demand.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::footprint::{self, FootprintInfo};
use crate::repo::{FOOTPRINT_SUFFIX, LibraryRepo, PRETTY_SUFFIX, SYMDIR_SUFFIX, SYMLIB_SUFFIX};
use crate::symbol::{self, SymbolInfo};
use crate::table::TableEntry;
use crate::{Kind, Result, fsutil};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LibFormat {
    Symdir,
    /// Legacy single-file symbol library; read-only until converted to a symdir.
    SingleFile,
    Pretty,
}

#[derive(Clone, Debug, Serialize)]
pub struct LibraryEntry {
    pub kind: Kind,
    pub name: String,
    pub format: LibFormat,
    pub path: String,
    pub in_table: bool,
    pub item_count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct SymbolEntry {
    pub lib: String,
    pub path: String,
    #[serde(flatten)]
    pub info: SymbolInfo,
}

#[derive(Clone, Debug, Serialize)]
pub struct ModelStatus {
    pub path: String,
    pub resolved: Option<String>,
    pub exists: bool,
    pub in_repo: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct FootprintEntry {
    pub lib: String,
    pub path: String,
    #[serde(flatten)]
    pub info: FootprintInfo,
    pub model_status: Vec<ModelStatus>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, Serialize)]
pub struct Problem {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub kind: Option<Kind>,
    pub lib: Option<String>,
    pub name: Option<String>,
    /// Name of an operation that fixes this problem, if one exists.
    pub fix: Option<&'static str>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Index {
    pub libraries: Vec<LibraryEntry>,
    pub symbols: Vec<SymbolEntry>,
    pub footprints: Vec<FootprintEntry>,
    pub problems: Vec<Problem>,
}

struct Builder<'a> {
    repo: &'a LibraryRepo,
    stock_models: Option<&'a Path>,
    index: Index,
}

impl Index {
    /// Scan the repo. `stock_models` resolves `${KICADxx_3DMODEL_DIR}` model paths.
    pub fn build(repo: &LibraryRepo, stock_models: Option<&Path>) -> Result<Index> {
        let mut b = Builder { repo, stock_models, index: Index::default() };
        b.scan_symbols()?;
        b.scan_footprints()?;
        b.check_tables()?;
        b.check_symbols();
        b.check_uids();
        let mut index = b.index;
        index.problems.sort_by(|a, b| (a.severity, &a.lib, &a.name).cmp(&(b.severity, &b.lib, &b.name)));
        Ok(index)
    }

    pub fn symbol(&self, lib: &str, name: &str) -> Option<&SymbolEntry> {
        self.symbols.iter().find(|s| s.lib == lib && s.info.name == name)
    }

    pub fn footprint(&self, lib: &str, name: &str) -> Option<&FootprintEntry> {
        self.footprints.iter().find(|f| f.lib == lib && f.info.name == name)
    }

    pub fn library(&self, kind: Kind, name: &str) -> Option<&LibraryEntry> {
        self.libraries.iter().find(|l| l.kind == kind && l.name == name)
    }

    pub fn symbol_by_uid(&self, uid: &str) -> Option<&SymbolEntry> {
        self.symbols.iter().find(|s| s.info.uid.as_deref() == Some(uid))
    }

    pub fn footprint_by_uid(&self, uid: &str) -> Option<&FootprintEntry> {
        self.footprints.iter().find(|f| f.info.uid.as_deref() == Some(uid))
    }

    /// Symbols in `lib` that derive from `name`.
    pub fn children_of(&self, lib: &str, name: &str) -> Vec<&SymbolEntry> {
        self.symbols.iter().filter(|s| s.lib == lib && s.info.extends.as_deref() == Some(name)).collect()
    }

    /// Repo symbols whose default Footprint property is `lib:name`.
    pub fn symbols_using_footprint(&self, fp_lib: &str, fp_name: &str) -> Vec<&SymbolEntry> {
        let target = format!("{fp_lib}:{fp_name}");
        self.symbols.iter().filter(|s| s.info.footprint == target).collect()
    }
}

impl Builder<'_> {
    fn problem(
        &mut self,
        severity: Severity,
        code: &'static str,
        message: String,
        item: Option<(Kind, &str, Option<&str>)>,
        fix: Option<&'static str>,
    ) {
        let (kind, lib, name) = match item {
            Some((k, l, n)) => (Some(k), Some(l.to_string()), n.map(String::from)),
            None => (None, None, None),
        };
        self.index.problems.push(Problem { severity, code, message, kind, lib, name, fix });
    }

    fn scan_symbols(&mut self) -> Result<()> {
        let dir = self.repo.kind_dir(Kind::Symbol);
        if !dir.is_dir() {
            return Ok(());
        }
        for path in fsutil::list_dir(&dir)? {
            let fname = fsutil::file_name(&path);
            if let Some(lib) = fsutil::strip_suffix(&fname, SYMDIR_SUFFIX).filter(|_| path.is_dir()) {
                let mut count = 0;
                for file in fsutil::list_dir(&path)? {
                    if !fsutil::file_name(&file).ends_with(SYMLIB_SUFFIX) {
                        continue;
                    }
                    count += self.add_symbol_file(lib, &file, true);
                }
                self.push_library(Kind::Symbol, lib, LibFormat::Symdir, &path, count);
            } else if let Some(lib) = fsutil::strip_suffix(&fname, SYMLIB_SUFFIX).filter(|_| path.is_file()) {
                let count = self.add_symbol_file(lib, &path, false);
                self.push_library(Kind::Symbol, lib, LibFormat::SingleFile, &path, count);
                self.problem(
                    Severity::Info,
                    "single_file_library",
                    format!("{lib} is a single-file library; convert it to a symdir to edit it here"),
                    Some((Kind::Symbol, lib, None)),
                    Some("convert_to_symdir"),
                );
            }
        }
        Ok(())
    }

    fn add_symbol_file(&mut self, lib: &str, file: &Path, symdir: bool) -> usize {
        let doc = match fsutil::read_doc(file) {
            Ok(d) => d,
            Err(e) => {
                self.problem(Severity::Error, "parse_error", e.to_string(), Some((Kind::Symbol, lib, None)), None);
                return 0;
            }
        };
        let syms: Vec<SymbolInfo> = symbol::symbols(&doc).map(symbol::info).collect();
        if symdir {
            let stem = fsutil::file_name(file).trim_end_matches(SYMLIB_SUFFIX).to_string();
            match syms.as_slice() {
                [s] if fsutil::file_stem_for(&s.name) != stem => self.problem(
                    Severity::Warning,
                    "name_mismatch",
                    format!("file {stem}{SYMLIB_SUFFIX} contains symbol {}", s.name),
                    Some((Kind::Symbol, lib, Some(&s.name))),
                    None,
                ),
                [_] => {}
                _ => self.problem(
                    Severity::Error,
                    "symdir_file_count",
                    format!("{} must contain exactly one symbol, found {}", self.repo.rel(file), syms.len()),
                    Some((Kind::Symbol, lib, None)),
                    None,
                ),
            }
        }
        let n = syms.len();
        let rel = self.repo.rel(file);
        for info in syms {
            self.index.symbols.push(SymbolEntry { lib: lib.to_string(), path: rel.clone(), info });
        }
        n
    }

    fn scan_footprints(&mut self) -> Result<()> {
        let dir = self.repo.kind_dir(Kind::Footprint);
        if !dir.is_dir() {
            return Ok(());
        }
        for path in fsutil::list_dir(&dir)? {
            let fname = fsutil::file_name(&path);
            let Some(lib) = fsutil::strip_suffix(&fname, PRETTY_SUFFIX).filter(|_| path.is_dir()) else { continue };
            let mut count = 0;
            for file in fsutil::list_dir(&path)? {
                let ff = fsutil::file_name(&file);
                let Some(stem) = fsutil::strip_suffix(&ff, FOOTPRINT_SUFFIX) else { continue };
                let doc = match fsutil::read_doc(&file) {
                    Ok(d) => d,
                    Err(e) => {
                        self.problem(
                            Severity::Error,
                            "parse_error",
                            e.to_string(),
                            Some((Kind::Footprint, lib, None)),
                            None,
                        );
                        continue;
                    }
                };
                let info = footprint::info(&doc);
                if fsutil::file_stem_for(&info.name) != stem {
                    self.problem(
                        Severity::Warning,
                        "name_mismatch",
                        format!("file {ff} contains footprint {}", info.name),
                        Some((Kind::Footprint, lib, Some(&info.name))),
                        None,
                    );
                }
                let model_status: Vec<ModelStatus> = info.models.iter().map(|m| self.model_status(m)).collect();
                for m in &model_status {
                    if !m.exists {
                        self.problem(
                            Severity::Warning,
                            "missing_model",
                            format!("3D model not found: {}", m.path),
                            Some((Kind::Footprint, lib, Some(&info.name))),
                            None,
                        );
                    } else if !m.in_repo {
                        self.problem(
                            Severity::Warning,
                            "model_outside_repo",
                            format!("3D model lives outside the library repo: {}", m.path),
                            Some((Kind::Footprint, lib, Some(&info.name))),
                            Some("copy_models"),
                        );
                    }
                }
                self.index.footprints.push(FootprintEntry {
                    lib: lib.to_string(),
                    path: self.repo.rel(&file),
                    info,
                    model_status,
                });
                count += 1;
            }
            self.push_library(Kind::Footprint, lib, LibFormat::Pretty, &path, count);
        }
        Ok(())
    }

    fn model_status(&self, path: &str) -> ModelStatus {
        let resolved = resolve_model_path(self.repo, self.stock_models, path);
        let exists = resolved.as_ref().is_some_and(|p| p.is_file());
        let in_repo = resolved.as_ref().is_some_and(|p| p.starts_with(self.repo.root()));
        ModelStatus {
            path: path.to_string(),
            resolved: resolved.map(|p| p.to_string_lossy().into_owned()),
            exists,
            in_repo,
        }
    }

    fn push_library(&mut self, kind: Kind, name: &str, format: LibFormat, path: &Path, item_count: usize) {
        self.index.libraries.push(LibraryEntry {
            kind,
            name: name.to_string(),
            format,
            path: self.repo.rel(path),
            in_table: false,
            item_count,
        });
    }

    fn check_tables(&mut self) -> Result<()> {
        for kind in [Kind::Symbol, Kind::Footprint] {
            let entries: Vec<TableEntry> = self.repo.table(kind)?.entries();
            let by_name: HashMap<&str, &TableEntry> = entries.iter().map(|e| (e.name.as_str(), e)).collect();
            let mut missing = Vec::new();
            for lib in self.index.libraries.iter_mut().filter(|l| l.kind == kind) {
                match by_name.get(lib.name.as_str()) {
                    Some(e) => {
                        lib.in_table = true;
                        let expected = expected_uri(self.repo, kind, lib);
                        if e.uri != expected {
                            missing.push((
                                Severity::Warning,
                                "table_uri",
                                format!("table entry {} points to {} instead of {expected}", lib.name, e.uri),
                                lib.name.clone(),
                            ));
                        }
                    }
                    None => missing.push((
                        Severity::Warning,
                        "not_in_table",
                        format!("library {} is not in the {} table", lib.name, kind.label()),
                        lib.name.clone(),
                    )),
                }
            }
            for (sev, code, msg, lib) in missing {
                self.problem(sev, code, msg, Some((kind, &lib, None)), Some("sync_tables"));
            }
            for e in &entries {
                if !self.index.libraries.iter().any(|l| l.kind == kind && l.name == e.name) {
                    self.problem(
                        Severity::Warning,
                        "table_orphan",
                        format!("{} table lists {} but its folder does not exist", kind.label(), e.name),
                        Some((kind, &e.name, None)),
                        Some("sync_tables"),
                    );
                }
            }
        }
        Ok(())
    }

    /// Resolve inherited pin/unit counts and report missing parents.
    fn check_symbols(&mut self) {
        let lookup: HashMap<(String, String), (usize, usize)> = self
            .index
            .symbols
            .iter()
            .map(|s| ((s.lib.clone(), s.info.name.clone()), (s.info.pin_count, s.info.unit_count)))
            .collect();
        let mut missing = Vec::new();
        for s in self.index.symbols.iter_mut() {
            if let Some(parent) = &s.info.extends {
                match lookup.get(&(s.lib.clone(), parent.clone())) {
                    Some(&(pins, units)) => {
                        s.info.pin_count = pins;
                        s.info.unit_count = units;
                    }
                    None => missing.push((s.lib.clone(), s.info.name.clone(), parent.clone())),
                }
            }
        }
        for (lib, name, parent) in missing {
            self.problem(
                Severity::Error,
                "missing_parent",
                format!("{name} derives from {parent}, which is not in {lib}"),
                Some((Kind::Symbol, &lib, Some(&name))),
                None,
            );
        }
    }

    fn check_uids(&mut self) {
        let mut seen: BTreeMap<String, Vec<(Kind, String, String)>> = BTreeMap::new();
        let mut missing: Vec<(Kind, String, String)> = Vec::new();
        let items = self
            .index
            .symbols
            .iter()
            .map(|s| (Kind::Symbol, &s.lib, &s.info.name, &s.info.uid))
            .chain(self.index.footprints.iter().map(|f| (Kind::Footprint, &f.lib, &f.info.name, &f.info.uid)));
        for (kind, lib, name, uid) in items {
            match uid {
                Some(u) => seen.entry(u.clone()).or_default().push((kind, lib.clone(), name.clone())),
                None => missing.push((kind, lib.clone(), name.clone())),
            }
        }
        for (uid, owners) in seen.into_iter().filter(|(_, o)| o.len() > 1) {
            for (kind, lib, name) in owners {
                self.problem(
                    Severity::Error,
                    "duplicate_uid",
                    format!(
                        "{} {lib}:{name} shares id {uid} with another item (copied outside KiCatalog?)",
                        kind.label()
                    ),
                    Some((kind, &lib, Some(&name))),
                    Some("regenerate_uid"),
                );
            }
        }
        for (kind, lib, name) in missing {
            self.problem(
                Severity::Info,
                "missing_uid",
                format!("{} {lib}:{name} has no {} yet", kind.label(), crate::UID_PROPERTY),
                Some((kind, &lib, Some(&name))),
                Some("assign_uids"),
            );
        }
    }
}

fn expected_uri(repo: &LibraryRepo, kind: Kind, lib: &LibraryEntry) -> String {
    match lib.format {
        LibFormat::SingleFile => format!("${{{}}}/symbols/{}{SYMLIB_SUFFIX}", crate::PATH_VAR, lib.name),
        _ => repo.table_uri(kind, &lib.name),
    }
}

/// Resolve a footprint's model path: `${KICATALOG}` against the repo, KiCad's versioned
/// 3D model variables against the stock model folder, absolute paths as they are.
pub fn resolve_model_path(repo: &LibraryRepo, stock_models: Option<&Path>, path: &str) -> Option<PathBuf> {
    if let Some(p) = repo.resolve_var_path(path) {
        return Some(p);
    }
    if let Some(rest) = strip_stock_model_var(path) {
        return stock_models.map(|d| d.join(rest));
    }
    let p = Path::new(path);
    p.is_absolute().then(|| p.to_path_buf())
}

/// `${KICAD10_3DMODEL_DIR}/X.3dshapes/Y.step` -> `X.3dshapes/Y.step` (any KiCad version).
pub fn strip_stock_model_var(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("${KICAD")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    let rest = rest[digits..].strip_prefix("_3DMODEL_DIR}")?;
    Some(rest.trim_start_matches(['/', '\\']))
}
