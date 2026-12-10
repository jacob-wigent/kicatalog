//! Locating the KiCad installation: `kicad-cli` and the stock library folders.
//! Every path can be overridden; detection only supplies defaults per platform.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct KicadOverrides {
    pub kicad_cli: Option<PathBuf>,
    pub symbol_dir: Option<PathBuf>,
    pub footprint_dir: Option<PathBuf>,
    pub model_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct KicadInstall {
    pub kicad_cli: Option<PathBuf>,
    pub version: Option<String>,
    pub symbol_dir: Option<PathBuf>,
    pub footprint_dir: Option<PathBuf>,
    pub model_dir: Option<PathBuf>,
}

/// Major version this build targets; used for KiCad's versioned path variables.
pub const KICAD_MAJOR: u32 = 10;

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

fn default_bin_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for base in [std::env::var_os("ProgramFiles"), std::env::var_os("ProgramW6432")].into_iter().flatten() {
            v.push(Path::new(&base).join("KiCad").join(format!("{KICAD_MAJOR}.0")).join("bin"));
        }
        if let Some(local) = dirs::data_local_dir() {
            v.push(local.join("Programs").join("KiCad").join(format!("{KICAD_MAJOR}.0")).join("bin"));
        }
    } else if cfg!(target_os = "macos") {
        v.push("/Applications/KiCad/KiCad.app/Contents/MacOS".into());
        if let Some(home) = dirs::home_dir() {
            v.push(home.join("Applications/KiCad/KiCad.app/Contents/MacOS"));
        }
    } else {
        v.extend(["/usr/bin", "/usr/local/bin", "/app/bin"].map(PathBuf::from));
    }
    v
}

/// Stock library root (`share/kicad` or the macOS SharedSupport folder) next to a binary.
fn share_dir_for(bin_dir: &Path) -> Option<PathBuf> {
    let candidates = if cfg!(target_os = "macos") {
        vec![bin_dir.join("../SharedSupport")]
    } else if cfg!(windows) {
        vec![bin_dir.join("../share/kicad")]
    } else {
        vec![bin_dir.join("../share/kicad"), "/usr/share/kicad".into(), "/usr/local/share/kicad".into()]
    };
    candidates
        .into_iter()
        .find(|p| p.join("symbols").is_dir())
        .map(|p| crate::fsutil::strip_verbatim(p.canonicalize().unwrap_or(p)))
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_dir())
}

impl KicadInstall {
    pub fn detect(overrides: &KicadOverrides) -> KicadInstall {
        let cli = overrides.kicad_cli.clone().filter(|p| p.is_file()).or_else(|| {
            default_bin_dirs()
                .into_iter()
                .map(|d| d.join(exe("kicad-cli")))
                .find(|p| p.is_file())
                .or_else(|| find_on_path(&exe("kicad-cli")))
        });
        let share = cli.as_deref().and_then(Path::parent).and_then(share_dir_for);
        let pick = |ov: &Option<PathBuf>, var: String, sub: &str| {
            ov.clone().or_else(|| env_dir(&var)).or_else(|| share.as_ref().map(|s| s.join(sub)).filter(|p| p.is_dir()))
        };
        let version = cli.as_deref().and_then(cli_version);
        KicadInstall {
            symbol_dir: pick(&overrides.symbol_dir, format!("KICAD{KICAD_MAJOR}_SYMBOL_DIR"), "symbols"),
            footprint_dir: pick(&overrides.footprint_dir, format!("KICAD{KICAD_MAJOR}_FOOTPRINT_DIR"), "footprints"),
            model_dir: pick(&overrides.model_dir, format!("KICAD{KICAD_MAJOR}_3DMODEL_DIR"), "3dmodels"),
            kicad_cli: cli,
            version,
        }
    }

    pub fn cli(&self) -> Result<&Path> {
        self.kicad_cli.as_deref().ok_or_else(|| Error::Tool("kicad-cli not found; set its location in settings".into()))
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

fn cli_version(cli: &Path) -> Option<String> {
    let out = hidden_command(cli).arg("--version").output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// Re-save a footprint exactly as the KiCad Footprint Editor would, using
/// `kicad-cli fp upgrade --force`. Stock footprints are written by KiCad's generator
/// script; normalising them on import means the user's first save in KiCad only shows
/// their own edit (verified byte for byte against a Footprint Editor save in Milestone 1).
pub fn normalize_footprint(cli: &Path, name: &str, text: &str) -> Result<String> {
    let tmp = tempfile::tempdir().map_err(Error::io(std::env::temp_dir()))?;
    let lib = tmp.path().join("normalize.pretty");
    let file = lib.join(format!("{}.kicad_mod", crate::fsutil::file_stem_for(name)));
    crate::fsutil::write_atomic(&file, text)?;
    let out = hidden_command(cli)
        .args(["fp", "upgrade", "--force"])
        .arg(&lib)
        .output()
        .map_err(|e| Error::Tool(format!("cannot run kicad-cli: {e}")))?;
    if !out.status.success() {
        return Err(Error::Tool(format!(
            "kicad-cli fp upgrade failed: {}{}",
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    crate::fsutil::read(&file)
}

/// A `Command` that does not flash a console window on Windows.
pub fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
