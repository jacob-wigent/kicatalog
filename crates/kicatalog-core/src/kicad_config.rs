//! KiCad's user configuration: checking and applying what KiCatalog needs.
//!
//! - path variable `KICATALOG` (kicad_common.json, environment.vars) -> library repo root
//! - global sym-lib-table: `KiCatalog_Libraries`, type Table, `${KICATALOG}/sym-lib-table`,
//!   hidden (atomics never appear in the chooser, but stay editable; Milestone 0)
//! - global fp-lib-table: `KiCatalog_Libraries`, type Table, `${KICATALOG}/fp-lib-table`
//! - global sym-lib-table: the HTTP library (default nickname `KiCatalog`) pointing at a
//!   generated `.kicad_httplib` in KiCatalog's own config folder
//!
//! Applying refuses while KiCad runs (KiCad rewrites kicad_common.json on exit) and backs
//! up every file it changes.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::kicad::{KICAD_MAJOR, hidden_command};
use crate::table::LibTable;
use crate::{Error, Kind, PATH_VAR, Result, fsutil, kicad_http};

pub const TABLE_ENTRY: &str = "KiCatalog_Libraries";
pub const DEFAULT_HTTP_NICKNAME: &str = "KiCatalog";

/// KiCad's per-user config folder for this major version.
pub fn default_config_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("KICAD_CONFIG_HOME") {
        return Some(PathBuf::from(home).join(format!("{KICAD_MAJOR}.0")));
    }
    let base = if cfg!(target_os = "macos") {
        dirs::home_dir()?.join("Library").join("Preferences").join("kicad")
    } else {
        // Windows: %APPDATA%\kicad; Linux: $XDG_CONFIG_HOME/kicad or ~/.config/kicad.
        dirs::config_dir()?.join("kicad")
    };
    Some(base.join(format!("{KICAD_MAJOR}.0")))
}

/// Names of running KiCad processes (empty if none, or if the check is unavailable).
pub fn running_kicad() -> Vec<String> {
    let out = if cfg!(windows) {
        hidden_command("tasklist").args(["/FO", "CSV", "/NH"]).output()
    } else {
        hidden_command("ps").args(["-A", "-o", "comm="]).output()
    };
    let Ok(out) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut found: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let name = l.trim().trim_start_matches('"').split(['"', ',']).next()?.trim();
            let base = Path::new(name).file_name()?.to_string_lossy().to_lowercase();
            let stem = base.trim_end_matches(".exe");
            ["kicad", "eeschema", "pcbnew", "kicad-cli"].contains(&stem).then(|| base.clone())
        })
        .filter(|n| !n.starts_with("kicad-cli"))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Missing,
    Differs,
}

#[derive(Clone, Debug, Serialize)]
pub struct SetupItem {
    pub key: &'static str,
    pub label: String,
    pub status: Status,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SetupReport {
    pub config_dir: Option<PathBuf>,
    pub httplib_path: PathBuf,
    pub items: Vec<SetupItem>,
    /// Entries that apply would remove (duplicates / earlier attempts), as "table: name".
    pub removals: Vec<String>,
    pub notes: Vec<String>,
    pub kicad_running: Vec<String>,
    pub all_ok: bool,
}

pub struct KicadSetup {
    pub config_dir: Option<PathBuf>,
    pub repo_root: PathBuf,
    pub httplib_path: PathBuf,
    pub port: u16,
    pub http_nickname: String,
    /// Tests only: skip the "is KiCad running" guard.
    pub skip_running_check: bool,
}

fn same_path(a: &str, b: &Path) -> bool {
    let norm = |s: &str| {
        let s = s.replace('\\', "/").trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(&b.to_string_lossy())
}

fn table_uri(kind: Kind) -> String {
    let file = match kind {
        Kind::Symbol => "sym-lib-table",
        Kind::Footprint => "fp-lib-table",
    };
    format!("${{{PATH_VAR}}}/{file}")
}

/// The path to write into a lib table for the httplib file (forward slashes, like KiCad).
fn uri_of(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Read kicad_common.json, keeping key order and number text exactly.
fn read_common(path: &Path) -> Result<serde_json::Value> {
    let text = fsutil::read(path)?;
    serde_json::from_str(&text).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

fn write_common_text(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string_pretty(v).expect("json serialises");
    s.push('\n');
    s
}

fn path_var(common: &serde_json::Value) -> Option<String> {
    common.get("environment")?.get("vars")?.get(PATH_VAR)?.as_str().map(String::from)
}

impl KicadSetup {
    fn dir(&self) -> Result<&Path> {
        self.config_dir.as_deref().ok_or_else(|| Error::NotFound("KiCad's configuration folder".into()))
    }

    fn httplib_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(&kicad_http::httplib_file(self.port)).expect("json serialises");
        s.push('\n');
        s
    }

    pub fn check(&self) -> Result<SetupReport> {
        let mut items = Vec::new();
        let mut removals = Vec::new();
        let mut notes = Vec::new();
        let dir = self.dir()?;
        if !dir.is_dir() {
            return Err(Error::NotFound(format!(
                "KiCad configuration folder {} (start KiCad once first)",
                dir.display()
            )));
        }

        // 1. the httplib file
        let current = fsutil::read(&self.httplib_path).ok();
        items.push(SetupItem {
            key: "httplib_file",
            label: "KiCad HTTP library file".into(),
            status: match &current {
                None => Status::Missing,
                Some(t) if *t == self.httplib_text() => Status::Ok,
                Some(_) => Status::Differs,
            },
            detail: format!("{} (port {})", self.httplib_path.display(), self.port),
        });

        // 2. path variable
        let common_path = dir.join("kicad_common.json");
        let common = read_common(&common_path)?;
        let var = path_var(&common);
        items.push(SetupItem {
            key: "path_var",
            label: format!("Path variable {PATH_VAR}"),
            status: match &var {
                None => Status::Missing,
                Some(v) if same_path(v, &self.repo_root) => Status::Ok,
                Some(_) => Status::Differs,
            },
            detail: match &var {
                Some(v) if !same_path(v, &self.repo_root) => format!("is {v}; should be {}", self.repo_root.display()),
                _ => self.repo_root.display().to_string(),
            },
        });
        if write_common_text(&common) != fsutil::read(&common_path)? {
            notes.push("kicad_common.json will be re-formatted when written (values are kept)".into());
        }
        if let Ok(os) = std::env::var(PATH_VAR)
            && !same_path(&os, &self.repo_root)
        {
            notes.push(format!("the {PATH_VAR} environment variable is set to {os}; it overrides KiCad's setting"));
        }

        // 3. tables
        for kind in [Kind::Symbol, Kind::Footprint] {
            let file = match kind {
                Kind::Symbol => "sym-lib-table",
                Kind::Footprint => "fp-lib-table",
            };
            let table = LibTable::load(&dir.join(file), kind)?;
            let entries = table.entries();
            let uri = table_uri(kind);
            let hidden = kind == Kind::Symbol;
            let want_label = if hidden { "hidden" } else { "visible" };
            let e = entries.iter().find(|e| e.name == TABLE_ENTRY);
            items.push(SetupItem {
                key: if kind == Kind::Symbol { "sym_table_entry" } else { "fp_table_entry" },
                label: format!("{file}: {TABLE_ENTRY} ({want_label} Table)"),
                status: match e {
                    None => Status::Missing,
                    Some(e) if e.lib_type == "Table" && e.uri == uri && e.hidden == hidden && !e.disabled => Status::Ok,
                    Some(_) => Status::Differs,
                },
                detail: uri.clone(),
            });
            if kind == Kind::Symbol {
                let http_uri = uri_of(&self.httplib_path);
                let h = entries.iter().find(|e| e.name == self.http_nickname);
                items.push(SetupItem {
                    key: "http_entry",
                    label: format!("{file}: {} (HTTP parts library)", self.http_nickname),
                    status: match h {
                        None => Status::Missing,
                        Some(e)
                            if e.lib_type == "HTTP"
                                && same_path(&e.uri, &self.httplib_path)
                                && !e.disabled
                                && !e.hidden =>
                        {
                            Status::Ok
                        }
                        Some(e) => {
                            if e.lib_type != "HTTP" {
                                removals.push(format!(
                                    "{file}: {} ({} entry, replaced by the HTTP library)",
                                    e.name, e.lib_type
                                ));
                            }
                            Status::Differs
                        }
                    },
                    detail: http_uri,
                });
            }
            for e in &entries {
                let ours = e.name == TABLE_ENTRY || (kind == Kind::Symbol && e.name == self.http_nickname);
                if !ours && e.uri == uri {
                    removals.push(format!("{file}: {} (duplicate of {TABLE_ENTRY})", e.name));
                }
                if !ours && e.uri.starts_with(&format!("${{{PATH_VAR}}}/")) && e.uri != uri {
                    notes.push(format!(
                        "{file}: {} points into the library repo directly ({}); consider removing it",
                        e.name, e.uri
                    ));
                }
            }
        }
        let all_ok = items.iter().all(|i| i.status == Status::Ok) && removals.is_empty();
        Ok(SetupReport {
            config_dir: self.config_dir.clone(),
            httplib_path: self.httplib_path.clone(),
            items,
            removals,
            notes,
            kicad_running: running_kicad(),
            all_ok,
        })
    }

    /// Make KiCad's configuration match. Returns a description of each change.
    /// `backup_dir` receives copies of every KiCad file before it is modified.
    pub fn apply(&self, backup_dir: &Path) -> Result<Vec<String>> {
        let running = if self.skip_running_check { Vec::new() } else { running_kicad() };
        if !running.is_empty() {
            return Err(Error::Conflict(format!(
                "close KiCad first ({} running): KiCad overwrites its settings when it exits",
                running.join(", ")
            )));
        }
        let dir = self.dir()?.to_path_buf();
        let mut changes = Vec::new();
        let backup = |file: &Path| -> Result<()> {
            std::fs::create_dir_all(backup_dir).map_err(Error::io(backup_dir))?;
            let dest = backup_dir.join(fsutil::file_name(file));
            std::fs::copy(file, &dest).map_err(Error::io(&dest))?;
            Ok(())
        };

        let text = self.httplib_text();
        if fsutil::read(&self.httplib_path).ok().as_deref() != Some(text.as_str()) {
            fsutil::write_atomic(&self.httplib_path, &text)?;
            changes.push(format!("wrote {}", self.httplib_path.display()));
        }

        let common_path = dir.join("kicad_common.json");
        let mut common = read_common(&common_path)?;
        if !path_var(&common).is_some_and(|v| same_path(&v, &self.repo_root)) {
            let root =
                common.as_object_mut().ok_or_else(|| Error::Invalid("kicad_common.json is not an object".into()))?;
            let env = root.entry("environment").or_insert_with(|| serde_json::json!({}));
            if !env.is_object() {
                *env = serde_json::json!({});
            }
            let vars = env.as_object_mut().expect("object").entry("vars").or_insert(serde_json::Value::Null);
            if !vars.is_object() {
                *vars = serde_json::json!({});
            }
            vars.as_object_mut()
                .expect("object")
                .insert(PATH_VAR.into(), serde_json::Value::String(self.repo_root.to_string_lossy().into_owned()));
            backup(&common_path)?;
            fsutil::write_atomic(&common_path, &write_common_text(&common))?;
            changes.push(format!("set path variable {PATH_VAR} = {}", self.repo_root.display()));
        }

        for kind in [Kind::Symbol, Kind::Footprint] {
            let file = match kind {
                Kind::Symbol => "sym-lib-table",
                Kind::Footprint => "fp-lib-table",
            };
            let path = dir.join(file);
            let mut table = LibTable::load(&path, kind)?;
            let uri = table_uri(kind);
            let mut changed = false;
            // Remove duplicates of our Table entry and non-HTTP entries using our nickname.
            for e in table.entries() {
                let dup = e.uri == uri && e.name != TABLE_ENTRY;
                let squatter = kind == Kind::Symbol && e.name == self.http_nickname && e.lib_type != "HTTP";
                if dup || squatter {
                    table.remove(&e.name);
                    changes.push(format!("{file}: removed {} ({} entry)", e.name, e.lib_type));
                    changed = true;
                }
            }
            if table.put(
                TABLE_ENTRY,
                "Table",
                &uri,
                "KiCatalog atomic libraries (managed by KiCatalog)",
                kind == Kind::Symbol,
            ) {
                changes.push(format!("{file}: set {TABLE_ENTRY}"));
                changed = true;
            }
            if kind == Kind::Symbol
                && table.put(
                    &self.http_nickname,
                    "HTTP",
                    &uri_of(&self.httplib_path),
                    "KiCatalog parts (needs the KiCatalog app)",
                    false,
                )
            {
                changes.push(format!("{file}: set {} (HTTP parts library)", self.http_nickname));
                changed = true;
            }
            if changed {
                if path.exists() {
                    backup(&path)?;
                }
                table.save()?;
            }
        }
        Ok(changes)
    }
}
