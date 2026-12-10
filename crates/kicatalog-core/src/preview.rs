//! SVG previews rendered by `kicad-cli`, cached by content hash.

use std::path::{Path, PathBuf};

use kicad_sexpr::Document;
use sha2::{Digest, Sha256};

use crate::kicad::{KicadInstall, hidden_command};
use crate::{Error, Result, fsutil};

#[derive(Clone, Debug)]
pub struct Previewer {
    cli: PathBuf,
    version: String,
    cache: PathBuf,
}

impl Previewer {
    pub fn new(install: &KicadInstall, cache: PathBuf) -> Result<Previewer> {
        Ok(Previewer { cli: install.cli()?.to_path_buf(), version: install.version.clone().unwrap_or_default(), cache })
    }

    pub fn default_cache_dir() -> PathBuf {
        dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("kicatalog").join("previews")
    }

    fn key(&self, kind: &str, name: &str, docs: &[(String, String)]) -> String {
        let mut h = Sha256::new();
        for part in [kind, &self.version, name] {
            h.update(part.as_bytes());
            h.update([0]);
        }
        for (n, text) in docs {
            h.update(n.as_bytes());
            h.update([0]);
            h.update(text.as_bytes());
            h.update([0]);
        }
        hex::encode(&h.finalize()[..16])
    }

    /// Render a symbol. `docs` holds the symbol first, then its `extends` ancestors, as
    /// (name, document). Returns one SVG per unit, in unit order.
    pub fn symbol(&self, name: &str, docs: &[(String, Document)]) -> Result<Vec<PathBuf>> {
        let texts: Vec<(String, String)> = docs.iter().map(|(n, d)| (n.clone(), d.write())).collect();
        let out = self.cache.join(self.key("sym", name, &texts));
        if let Some(files) = cached(&out)? {
            return Ok(files);
        }
        let tmp = tempfile::tempdir().map_err(Error::io(std::env::temp_dir()))?;
        let lib = tmp.path().join("preview.kicad_symdir");
        for (n, text) in &texts {
            fsutil::write_atomic(&lib.join(format!("{}.kicad_sym", fsutil::file_stem_for(n))), text)?;
        }
        let render = tmp.path().join("out");
        std::fs::create_dir_all(&render).map_err(Error::io(&render))?;
        self.run(&["sym", "export", "svg"], &lib, &["--symbol", name], &render)?;
        publish(&render, &out)
    }

    /// Render a footprint from its `.kicad_mod` text.
    pub fn footprint(&self, name: &str, doc: &Document) -> Result<PathBuf> {
        let text = doc.write();
        let out = self.cache.join(self.key("fp", name, &[(name.to_string(), text.clone())]));
        if let Some(files) = cached(&out)? {
            return files.into_iter().next().ok_or_else(|| Error::Tool("empty preview cache".into()));
        }
        let tmp = tempfile::tempdir().map_err(Error::io(std::env::temp_dir()))?;
        let lib = tmp.path().join("preview.pretty");
        fsutil::write_atomic(&lib.join(format!("{}.kicad_mod", fsutil::file_stem_for(name))), &text)?;
        let render = tmp.path().join("out");
        std::fs::create_dir_all(&render).map_err(Error::io(&render))?;
        self.run(&["fp", "export", "svg"], &lib, &[], &render)?;
        publish(&render, &out)?.into_iter().next().ok_or_else(|| Error::Tool("kicad-cli produced no SVG".into()))
    }

    fn run(&self, sub: &[&str], input: &Path, extra: &[&str], out: &Path) -> Result<()> {
        let output = hidden_command(&self.cli)
            .args(sub)
            .arg(input)
            .args(extra)
            .arg("-o")
            .arg(out)
            .output()
            .map_err(|e| Error::Tool(format!("cannot run kicad-cli: {e}")))?;
        if !output.status.success() {
            return Err(Error::Tool(format!(
                "kicad-cli failed: {}{}",
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }
}

/// A repo symbol and its `extends` ancestors as one-symbol documents, ready for
/// [`Previewer::symbol`].
pub fn repo_symbol_chain(
    repo: &crate::LibraryRepo,
    index: &crate::Index,
    lib: &str,
    name: &str,
) -> Result<Vec<(String, Document)>> {
    let mut out = Vec::new();
    let mut current = name.to_string();
    for _ in 0..16 {
        let entry = index.symbol(lib, &current).ok_or_else(|| Error::NotFound(format!("symbol {lib}:{current}")))?;
        let doc = fsutil::read_doc(&repo.root().join(&entry.path))?;
        let doc = if crate::symbol::symbols(&doc).count() > 1 { crate::symbol::extract(&doc, &current)? } else { doc };
        out.push((current.clone(), doc));
        match &entry.info.extends {
            Some(p) => current = p.clone(),
            None => return Ok(out),
        }
    }
    Err(Error::Invalid(format!("symbol inheritance too deep for {lib}:{name}")))
}

fn svgs_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> =
        fsutil::list_dir(dir)?.into_iter().filter(|p| p.extension().is_some_and(|e| e == "svg")).collect();
    // "<name>_unit2.svg" sorts before "<name>_unit10.svg" only with a numeric key.
    files.sort_by_key(|p| {
        let n = fsutil::file_name(p);
        let unit = n.rsplit("_unit").next().and_then(|s| s.trim_end_matches(".svg").parse::<u32>().ok()).unwrap_or(0);
        (unit, n)
    });
    Ok(files)
}

fn cached(dir: &Path) -> Result<Option<Vec<PathBuf>>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let files = svgs_in(dir)?;
    Ok((!files.is_empty()).then_some(files))
}

/// Move a finished render into the cache. If another request won the race, use its result.
fn publish(render: &Path, out: &Path) -> Result<Vec<PathBuf>> {
    if svgs_in(render)?.is_empty() {
        return Err(Error::Tool("kicad-cli produced no SVG".into()));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(Error::io(parent))?;
    }
    if std::fs::rename(render, out).is_err() && !out.is_dir() {
        copy_dir(render, out)?;
    }
    svgs_in(out)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(Error::io(to))?;
    for f in fsutil::list_dir(from)? {
        let dest = to.join(f.file_name().unwrap_or_default());
        std::fs::copy(&f, &dest).map_err(Error::io(&dest))?;
    }
    Ok(())
}
