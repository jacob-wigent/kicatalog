//! Git through the `git` command, so the user's existing credentials and config apply.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::kicad::hidden_command;
use crate::{Error, Result};

#[derive(Clone, Debug)]
pub struct Git {
    root: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GitStatus {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Changed, added, deleted or untracked paths.
    pub dirty: usize,
    pub conflicts: usize,
    /// A merge, rebase, cherry-pick or revert is in progress.
    pub in_progress: Option<String>,
}

/// Paths that belong to the library and are committed by KiCatalog.
pub const LIBRARY_PATHS: &[&str] =
    &["symbols", "footprints", "models", "parts", "registry", "sym-lib-table", "fp-lib-table"];

impl Git {
    pub fn new(root: &Path) -> Git {
        Git { root: root.to_path_buf() }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let out = hidden_command("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .map_err(|e| Error::Tool(format!("cannot run git: {e}")))?;
        if !out.status.success() {
            return Err(Error::Tool(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn is_repo(&self) -> bool {
        self.run(&["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s.trim() == "true")
    }

    pub fn init(&self) -> Result<()> {
        self.run(&["init"]).map(|_| ())
    }

    pub fn status(&self) -> Result<GitStatus> {
        if !self.is_repo() {
            return Ok(GitStatus::default());
        }
        let mut st = GitStatus { is_repo: true, ..Default::default() };
        for line in self.run(&["status", "--porcelain=v2", "--branch", "--untracked-files=all"])?.lines() {
            if let Some(h) = line.strip_prefix("# branch.head ") {
                st.branch = (h != "(detached)").then(|| h.to_string());
            } else if let Some(u) = line.strip_prefix("# branch.upstream ") {
                st.upstream = Some(u.to_string());
            } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
                let mut it = ab.split_whitespace();
                st.ahead = it.next().and_then(|a| a.trim_start_matches('+').parse().ok()).unwrap_or(0);
                st.behind = it.next().and_then(|b| b.trim_start_matches('-').parse().ok()).unwrap_or(0);
            } else if line.starts_with("u ") {
                st.conflicts += 1;
            } else if !line.starts_with('#') && !line.is_empty() {
                st.dirty += 1;
            }
        }
        let git_dir = PathBuf::from(self.run(&["rev-parse", "--absolute-git-dir"])?.trim());
        for (marker, what) in [
            ("MERGE_HEAD", "merge"),
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
        ] {
            if git_dir.join(marker).exists() {
                st.in_progress = Some(what.to_string());
                break;
            }
        }
        Ok(st)
    }

    /// Refuse edits while a merge/rebase is in progress or conflicts exist.
    pub fn ensure_editable(&self) -> Result<()> {
        let st = self.status()?;
        if let Some(op) = st.in_progress {
            return Err(Error::Conflict(format!(
                "a git {op} is in progress in the library repo; finish it before editing"
            )));
        }
        if st.conflicts > 0 {
            return Err(Error::Conflict(format!(
                "the library repo has {} conflicted files; resolve them before editing",
                st.conflicts
            )));
        }
        Ok(())
    }

    /// Commit the current state of `paths` (additions, edits and deletions). Paths outside
    /// the list are left alone. Returns the new commit id, or None if nothing changed.
    pub fn commit_paths(&self, paths: &[PathBuf], message: &str) -> Result<Option<String>> {
        let rels: Vec<String> = paths
            .iter()
            .map(|p| crate::fsutil::rel(&self.root, p))
            .filter(|r| !r.is_empty())
            .filter(|r| self.root.join(r).exists() || self.run(&["ls-files", "--error-unmatch", "--", r]).is_ok())
            .collect();
        if rels.is_empty() {
            return Ok(None);
        }
        let mut add = vec!["add", "-A", "--"];
        add.extend(rels.iter().map(String::as_str));
        self.run(&add)?;
        let mut diff = vec!["diff", "--cached", "--name-only", "--"];
        diff.extend(rels.iter().map(String::as_str));
        if self.run(&diff)?.trim().is_empty() {
            return Ok(None);
        }
        let mut commit = vec!["commit", "--quiet", "-m", message, "--"];
        commit.extend(rels.iter().map(String::as_str));
        self.run(&commit)?;
        Ok(Some(self.run(&["rev-parse", "--short", "HEAD"])?.trim().to_string()))
    }

    /// Commit library changes made outside KiCatalog (e.g. drawing in KiCad) so that the
    /// next KiCatalog commit contains only its own change and nothing can be lost.
    pub fn snapshot_external_changes(&self) -> Result<Option<String>> {
        let paths: Vec<PathBuf> = LIBRARY_PATHS.iter().map(|p| self.root.join(p)).collect();
        self.commit_paths(&paths, "Record library changes made outside KiCatalog")
    }
}
