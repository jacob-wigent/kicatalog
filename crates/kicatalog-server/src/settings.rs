//! Machine-specific settings, stored in the platform config folder (never in a repo).

use std::path::PathBuf;

use kicatalog_core::kicad::KicadOverrides;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub library: Option<PathBuf>,
    pub port: Option<u16>,
    pub kicad: KicadOverrides,
    /// KiCad's user config folder, if not the platform default (on Windows: %APPDATA%/kicad/10.0).
    pub kicad_config_dir: Option<PathBuf>,
    /// Nickname of the HTTP parts library in KiCad (default "KiCatalog"). Placed parts are
    /// recorded as "<nickname>:<MPN>", so changing it later breaks their links.
    pub http_nickname: Option<String>,
    /// KiCad projects whose schematics KiCatalog checks.
    pub projects: Vec<PathBuf>,
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("kicatalog").join("settings.json"))
    }

    pub fn load() -> Settings {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).expect("settings serialise"))
    }
}

/// KiCatalog's own folders (not KiCad's).
pub fn app_config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("kicatalog")
}

/// A fresh folder for backups of files KiCatalog is about to change outside the repo.
pub fn backup_dir(what: &str) -> PathBuf {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("kicatalog")
        .join("backups")
        .join(format!("{secs}-{what}"))
}
