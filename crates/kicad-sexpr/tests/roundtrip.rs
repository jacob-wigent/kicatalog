//! Round-trip tests against real KiCad files.
//!
//! `fixtures` runs always. `installed_kicad_libraries` re-writes every stock symbol,
//! footprint, schematic and library table of the local KiCad installation and is ignored by
//! default (run with `cargo test -p kicad-sexpr -- --ignored`). Point `KICAD_SHARE_DIR` at
//! KiCad's `share/kicad` folder if it is not in the default location for this platform.

use std::path::{Path, PathBuf};

use kicad_sexpr::Document;

fn roundtrip(path: &Path) -> Result<(), String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = Document::parse(&src).map_err(|e| format!("{}: {e}", path.display()))?;
    if doc.write() != src {
        return Err(format!("{}: output differs from input", path.display()));
    }
    Ok(())
}

#[test]
fn fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e != "md") {
            roundtrip(&path).unwrap();
            n += 1;
        }
    }
    assert!(n >= 4, "expected fixture files");
}

fn share_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("KICAD_SHARE_DIR") {
        return Some(dir.into());
    }
    let candidates: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\KiCad\10.0\share\kicad"]
    } else if cfg!(target_os = "macos") {
        &["/Applications/KiCad/KiCad.app/Contents/SharedSupport"]
    } else {
        &["/usr/share/kicad", "/usr/local/share/kicad"]
    };
    candidates.iter().map(PathBuf::from).find(|p| p.join("symbols").is_dir())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".3dshapes")) {
                continue;
            }
            collect(&p, out);
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str())
            && (matches!(ext, "kicad_sym" | "kicad_mod" | "kicad_sch" | "kicad_pcb")
                || p.file_name().is_some_and(|n| n.to_string_lossy().ends_with("lib-table")))
        {
            out.push(p);
        }
    }
}

#[test]
#[ignore = "slow: re-writes every file of the local KiCad installation"]
fn installed_kicad_libraries() {
    let Some(share) = share_dir() else {
        eprintln!("KiCad share dir not found; set KICAD_SHARE_DIR");
        return;
    };
    let mut files = Vec::new();
    for sub in ["symbols", "footprints", "demos", "template"] {
        collect(&share.join(sub), &mut files);
    }
    // Malformed files shipped by KiCad itself (stray ')' closes the root early).
    const KNOWN_BAD: &[&str] = &["CONN-SMD_5P-P0.50_HCTL_HC-FPC-05-09-5RLTAG.kicad_mod"];
    let failures: Vec<String> =
        files.iter().filter(|p| !KNOWN_BAD.iter().any(|b| p.ends_with(b))).filter_map(|p| roundtrip(p).err()).collect();
    eprintln!("checked {} files, {} failures", files.len(), failures.len());
    assert!(failures.is_empty(), "{}", failures[..failures.len().min(20)].join("\n"));
}
