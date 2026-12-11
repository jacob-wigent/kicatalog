//! Layout of a library repo on disk.

use std::path::{Path, PathBuf};

use crate::table::LibTable;
use crate::{Error, Kind, PATH_VAR, Result, fsutil};

pub const SYMDIR_SUFFIX: &str = ".kicad_symdir";
pub const SYMLIB_SUFFIX: &str = ".kicad_sym";
pub const PRETTY_SUFFIX: &str = ".pretty";
pub const FOOTPRINT_SUFFIX: &str = ".kicad_mod";
pub const MODELS_SUFFIX: &str = ".3dshapes";

#[derive(Clone, Debug)]
pub struct LibraryRepo {
    root: PathBuf,
}

impl LibraryRepo {
    pub fn open(root: impl Into<PathBuf>) -> Result<LibraryRepo> {
        let root: PathBuf = root.into();
        if !root.is_dir() {
            return Err(Error::NotFound(format!("library folder {}", root.display())));
        }
        let root = root.canonicalize().map_err(Error::io(&root))?;
        Ok(LibraryRepo { root: fsutil::strip_verbatim(root) })
    }

    /// Create the folder skeleton and empty library tables (idempotent).
    pub fn init(root: impl Into<PathBuf>) -> Result<LibraryRepo> {
        let root: PathBuf = root.into();
        for sub in ["symbols", "footprints", "models", "parts", "registry"] {
            let d = root.join(sub);
            std::fs::create_dir_all(&d).map_err(Error::io(&d))?;
            let keep = d.join(".gitkeep");
            if fsutil::list_dir(&d)?.is_empty() {
                std::fs::write(&keep, "").map_err(Error::io(&keep))?;
            }
        }
        let repo = LibraryRepo::open(&root)?;
        crate::registry::Registry::write_defaults(repo.root())?;
        for kind in [Kind::Symbol, Kind::Footprint] {
            let path = repo.table_path(kind);
            if !path.exists() {
                LibTable::load(&path, kind)?.save()?;
            }
        }
        Ok(repo)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn kind_dir(&self, kind: Kind) -> PathBuf {
        self.root.join(match kind {
            Kind::Symbol => "symbols",
            Kind::Footprint => "footprints",
        })
    }

    pub fn models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    pub fn table_path(&self, kind: Kind) -> PathBuf {
        self.root.join(match kind {
            Kind::Symbol => "sym-lib-table",
            Kind::Footprint => "fp-lib-table",
        })
    }

    pub fn table(&self, kind: Kind) -> Result<LibTable> {
        LibTable::load(&self.table_path(kind), kind)
    }

    /// Folder of a symdir symbol library or `.pretty` footprint library.
    pub fn library_dir(&self, kind: Kind, lib: &str) -> PathBuf {
        let suffix = match kind {
            Kind::Symbol => SYMDIR_SUFFIX,
            Kind::Footprint => PRETTY_SUFFIX,
        };
        self.kind_dir(kind).join(format!("{lib}{suffix}"))
    }

    /// File of one symbol (in a symdir library) or footprint.
    pub fn item_path(&self, kind: Kind, lib: &str, name: &str) -> PathBuf {
        let ext = match kind {
            Kind::Symbol => SYMLIB_SUFFIX,
            Kind::Footprint => FOOTPRINT_SUFFIX,
        };
        self.library_dir(kind, lib).join(format!("{}{ext}", fsutil::file_stem_for(name)))
    }

    /// The uri written into the repo's library tables.
    pub fn table_uri(&self, kind: Kind, lib: &str) -> String {
        let (sub, suffix) = match kind {
            Kind::Symbol => ("symbols", SYMDIR_SUFFIX),
            Kind::Footprint => ("footprints", PRETTY_SUFFIX),
        };
        format!("${{{PATH_VAR}}}/{sub}/{lib}{suffix}")
    }

    /// Folder for the 3D models belonging to a footprint library.
    pub fn model_lib_dir(&self, fp_lib: &str) -> PathBuf {
        self.models_dir().join(format!("{fp_lib}{MODELS_SUFFIX}"))
    }

    /// Model path as written into footprints, using the repo path variable.
    pub fn model_uri(&self, fp_lib: &str, file: &str) -> String {
        format!("${{{PATH_VAR}}}/models/{fp_lib}{MODELS_SUFFIX}/{file}")
    }

    /// Where a footprint's 3D models belong. Models are bound to their footprint, as if
    /// embedded: `models/<fp lib>.3dshapes/<footprint>.<ext>`, so the models folder mirrors
    /// the footprints folder. One uri per entry of `models`, in order.
    pub fn bound_model_uris(&self, fp_lib: &str, fp_name: &str, models: &[String]) -> Vec<String> {
        bound_model_files(fp_name, models).iter().map(|f| self.model_uri(fp_lib, f)).collect()
    }

    /// Resolve `${KICATALOG}`-relative paths to the filesystem.
    pub fn resolve_var_path(&self, path: &str) -> Option<PathBuf> {
        let prefix = format!("${{{PATH_VAR}}}/");
        path.strip_prefix(&prefix).map(|rest| self.root.join(rest))
    }

    pub fn rel(&self, path: &Path) -> String {
        fsutil::rel(&self.root, path)
    }
}

/// File names for a footprint's models: `<footprint>.<ext>` keeping each model's own
/// extension; a second model with the same extension gets `_2`, then `_3`, and so on.
pub fn bound_model_files(fp_name: &str, models: &[String]) -> Vec<String> {
    let stem = fsutil::file_stem_for(fp_name);
    let mut used: Vec<String> = Vec::new();
    for m in models {
        let ext = model_extension(m);
        let mut n = 1;
        loop {
            let base = if n == 1 { stem.clone() } else { format!("{stem}_{n}") };
            let file = match &ext {
                Some(e) => format!("{base}.{e}"),
                None => base,
            };
            if !used.iter().any(|u| u.eq_ignore_ascii_case(&file)) {
                used.push(file);
                break;
            }
            n += 1;
        }
    }
    used
}

fn model_extension(path: &str) -> Option<String> {
    let file = path.rsplit(['/', '\\']).next()?;
    file.rsplit_once('.').map(|(_, e)| e.to_string()).filter(|e| !e.is_empty())
}
