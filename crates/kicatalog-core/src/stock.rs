//! Read-only access to KiCad's stock libraries, for importing single items.

use std::path::{Path, PathBuf};

use kicad_sexpr::Document;
use serde::Serialize;

use crate::kicad::KicadInstall;
use crate::repo::{FOOTPRINT_SUFFIX, PRETTY_SUFFIX, SYMDIR_SUFFIX, SYMLIB_SUFFIX};
use crate::{Error, Kind, Result, fsutil, symbol};

#[derive(Clone, Debug)]
pub struct Stock {
    pub symbol_dir: Option<PathBuf>,
    pub footprint_dir: Option<PathBuf>,
    pub model_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct StockItem {
    pub lib: String,
    pub name: String,
}

impl Stock {
    pub fn from_install(k: &KicadInstall) -> Stock {
        Stock {
            symbol_dir: k.symbol_dir.clone(),
            footprint_dir: k.footprint_dir.clone(),
            model_dir: k.model_dir.clone(),
        }
    }

    fn dir(&self, kind: Kind) -> Result<&Path> {
        let d = match kind {
            Kind::Symbol => &self.symbol_dir,
            Kind::Footprint => &self.footprint_dir,
        };
        d.as_deref().ok_or_else(|| Error::NotFound(format!("KiCad stock {} libraries", kind.label())))
    }

    /// Every stock item as (library, name). Symbols come from symdir file names, which
    /// KiCad 10 ships alongside the single-file libraries, so no file has to be parsed.
    pub fn catalog(&self, kind: Kind) -> Result<Vec<StockItem>> {
        let dir = self.dir(kind)?;
        let mut out = Vec::new();
        for path in fsutil::list_dir(dir)? {
            let fname = fsutil::file_name(&path);
            let (lib, ext) = match kind {
                Kind::Symbol => (fsutil::strip_suffix(&fname, SYMDIR_SUFFIX), SYMLIB_SUFFIX),
                Kind::Footprint => (fsutil::strip_suffix(&fname, PRETTY_SUFFIX), FOOTPRINT_SUFFIX),
            };
            let Some(lib) = lib.filter(|_| path.is_dir()) else { continue };
            for file in fsutil::list_dir(&path)? {
                if let Some(name) = fsutil::strip_suffix(&fsutil::file_name(&file), ext) {
                    out.push(StockItem { lib: lib.to_string(), name: name.to_string() });
                }
            }
        }
        if kind == Kind::Symbol && out.is_empty() {
            // Older layouts: single-file libraries only.
            for path in fsutil::list_dir(dir)? {
                if let Some(lib) = fsutil::strip_suffix(&fsutil::file_name(&path), SYMLIB_SUFFIX) {
                    let doc = fsutil::read_doc(&path)?;
                    out.extend(
                        symbol::symbols(&doc).map(|s| StockItem { lib: lib.to_string(), name: symbol::name(s) }),
                    );
                }
            }
        }
        Ok(out)
    }

    /// A one-symbol document for a stock symbol.
    pub fn symbol_doc(&self, lib: &str, name: &str) -> Result<Document> {
        let dir = self.dir(Kind::Symbol)?;
        let file =
            dir.join(format!("{lib}{SYMDIR_SUFFIX}")).join(format!("{}{SYMLIB_SUFFIX}", fsutil::file_stem_for(name)));
        if file.is_file() {
            return fsutil::read_doc(&file);
        }
        let single = dir.join(format!("{lib}{SYMLIB_SUFFIX}"));
        if single.is_file() {
            return symbol::extract(&fsutil::read_doc(&single)?, name);
        }
        Err(Error::NotFound(format!("stock symbol {lib}:{name}")))
    }

    pub fn footprint_path(&self, lib: &str, name: &str) -> Result<PathBuf> {
        let p = self
            .dir(Kind::Footprint)?
            .join(format!("{lib}{PRETTY_SUFFIX}"))
            .join(format!("{}{FOOTPRINT_SUFFIX}", fsutil::file_stem_for(name)));
        if p.is_file() { Ok(p) } else { Err(Error::NotFound(format!("stock footprint {lib}:{name}"))) }
    }

    /// Files needed to render a stock symbol (itself plus its `extends` ancestors).
    pub fn symbol_files(&self, lib: &str, name: &str) -> Result<Vec<(String, Document)>> {
        let mut out = Vec::new();
        let mut current = name.to_string();
        for _ in 0..16 {
            let doc = self.symbol_doc(lib, &current)?;
            let parent = symbol::info(symbol::single(&doc)?).extends;
            out.push((current.clone(), doc));
            match parent {
                Some(p) => current = p,
                None => return Ok(out),
            }
        }
        Err(Error::Invalid(format!("symbol inheritance too deep for {lib}:{name}")))
    }
}
