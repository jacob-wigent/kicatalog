use std::path::{Path, PathBuf};

use kicad_sexpr::Document;

use crate::{Error, Result};

pub fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(Error::io(path))
}

pub fn read_doc(path: &Path) -> Result<Document> {
    let src = read(path)?;
    Document::parse(&src).map_err(|source| Error::Parse { path: path.to_path_buf(), source })
}

/// Write via a temporary file in the same folder and rename, so a crash never leaves a
/// half-written library file behind.
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let dir = path.parent().ok_or_else(|| Error::Invalid(format!("no parent folder: {}", path.display())))?;
    std::fs::create_dir_all(dir).map_err(Error::io(dir))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(Error::io(dir))?;
    std::io::Write::write_all(&mut tmp, contents.as_bytes()).map_err(Error::io(path))?;
    tmp.persist(path).map_err(|e| Error::Io { path: path.to_path_buf(), source: e.error })?;
    Ok(())
}

pub fn write_doc(path: &Path, doc: &Document) -> Result<()> {
    write_atomic(path, &doc.write())
}

/// File stem for a symbol or footprint name. KiCad names are usually filename-safe; the
/// characters Windows forbids are replaced with KiCad-style `{token}` escapes.
pub fn file_stem_for(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '/' => out.push_str("{slash}"),
            '\\' => out.push_str("{backslash}"),
            ':' => out.push_str("{colon}"),
            '*' => out.push_str("{asterisk}"),
            '?' => out.push_str("{question}"),
            '"' => out.push_str("{dblquote}"),
            '<' => out.push_str("{lt}"),
            '>' => out.push_str("{gt}"),
            '|' => out.push_str("{bar}"),
            c => out.push(c),
        }
    }
    out
}

/// Symbol names may not contain whitespace: surrounding whitespace is trimmed and any other
/// whitespace becomes an underscore ("R Small" -> "R_Small").
pub fn normalize_symbol_name(name: &str) -> String {
    name.trim().chars().map(|c| if c.is_whitespace() { '_' } else { c }).collect()
}

/// A key for comparing paths: forward slashes, and case-folded where the file system is
/// case-insensitive (Windows, macOS).
pub fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s }
}

/// Validate a library or item name typed by the user.
pub fn validate_name(name: &str, what: &str) -> Result<()> {
    if name.trim().is_empty() || name != name.trim() {
        return Err(Error::Invalid(format!("{what} name must not be empty or have surrounding spaces")));
    }
    if name.contains(':') {
        return Err(Error::Invalid(format!(
            "{what} name must not contain ':' (KiCad uses it as the library separator)"
        )));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid(format!("{what} name contains control characters")));
    }
    Ok(())
}

/// Library names become folder names, so they are restricted further.
pub fn validate_library_name(name: &str) -> Result<()> {
    validate_name(name, "library")?;
    if name.chars().any(|c| matches!(c, '/' | '\\' | '*' | '?' | '"' | '<' | '>' | '|' | '{' | '}' | '$')) {
        return Err(Error::Invalid("library name must not contain / \\ * ? \" < > | { } $".into()));
    }
    Ok(())
}

pub fn list_dir(path: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> =
        std::fs::read_dir(path).map_err(Error::io(path))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    out.sort();
    Ok(out)
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Strip a suffix such as ".kicad_symdir" from a file name.
pub fn strip_suffix<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    name.strip_suffix(suffix).filter(|s| !s.is_empty())
}

/// `canonicalize` on Windows returns `\\?\C:\...`, which git and KiCad do not like.
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

/// Path relative to `base` with forward slashes, for display and git.
pub fn rel(base: &Path, path: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).to_string_lossy().replace('\\', "/")
}
