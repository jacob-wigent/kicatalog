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

/// A library file that differed from HEAD before an operation (edited in KiCad, for
/// example), captured so the operation can be committed without sweeping it in.
#[derive(Clone, Debug)]
pub struct OutsideChange {
    /// Path relative to the library root, with forward slashes.
    pub path: String,
    /// The file's content at capture time, already stored in git's object database (so it
    /// is recoverable even before anything is committed); None if the file was deleted.
    pub blob: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct OpCommit {
    /// The operation's own commit.
    pub commit: Option<String>,
    /// A commit recording outside changes the operation could not avoid (see
    /// [`Git::commit_operation`]), with the paths it recorded.
    pub recorded: Option<(String, Vec<String>)>,
}

/// Compare repo-relative paths the way the file system does.
fn rel_key(s: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s.to_string() }
}

impl Git {
    pub fn new(root: &Path) -> Git {
        Git { root: root.to_path_buf() }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.run_with(&self.root, args, None, None)
    }

    /// Run git in `dir`, optionally with a separate index file and text on stdin.
    fn run_with(&self, dir: &Path, args: &[&str], index_file: Option<&Path>, stdin: Option<&str>) -> Result<String> {
        use std::io::Write;
        use std::process::Stdio;
        let mut cmd = hidden_command("git");
        cmd.arg("-C").arg(dir).args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        if let Some(f) = index_file {
            cmd.env("GIT_INDEX_FILE", f);
        }
        let mut child = cmd.spawn().map_err(|e| Error::Tool(format!("cannot run git: {e}")))?;
        if let Some(text) = stdin {
            let mut pipe = child.stdin.take().expect("stdin is piped");
            pipe.write_all(text.as_bytes()).map_err(|e| Error::Tool(format!("cannot write to git: {e}")))?;
        }
        let out = child.wait_with_output().map_err(|e| Error::Tool(format!("cannot run git: {e}")))?;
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

    /// Library root relative to the top of the git work tree ("" or "sub/dir/").
    fn prefix(&self) -> Result<String> {
        Ok(self.run(&["rev-parse", "--show-prefix"])?.trim().to_string())
    }

    /// Store files' current content in the object database; one blob id per path.
    fn hash_files(&self, rels: &[&str], write: bool) -> Result<Vec<String>> {
        if rels.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["hash-object"];
        if write {
            args.push("-w");
        }
        args.push("--stdin-paths");
        let out = self.run_with(&self.root, &args, None, Some(&(rels.join("\n") + "\n")))?;
        let ids: Vec<String> = out.lines().map(|l| l.trim().to_string()).collect();
        if ids.len() != rels.len() {
            return Err(Error::Tool("git hash-object returned an unexpected number of ids".into()));
        }
        Ok(ids)
    }

    /// Library files that currently differ from HEAD (modified, added, deleted or
    /// untracked). Their content is written to git's object database, so it can be
    /// committed later exactly as it is now, even after an operation rewrites the file.
    pub fn outside_changes(&self) -> Result<Vec<OutsideChange>> {
        let prefix = self.prefix()?;
        let mut args = vec!["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--"];
        args.extend(LIBRARY_PATHS);
        let out = self.run(&args)?;
        let paths: Vec<String> = out
            .split('\0')
            .filter(|e| e.len() > 3)
            .map(|e| e[3..].strip_prefix(prefix.as_str()).unwrap_or(&e[3..]).to_string())
            .collect();
        let existing: Vec<&str> =
            paths.iter().filter(|p| self.root.join(p).is_file()).map(String::as_str).collect();
        let blobs = self.hash_files(&existing, true)?;
        let mut by_path: std::collections::HashMap<&str, String> = existing.iter().copied().zip(blobs).collect();
        Ok(paths.iter().map(|p| OutsideChange { blob: by_path.remove(p.as_str()), path: p.clone() }).collect())
    }

    /// Commit an operation's `touched` paths without committing outside changes.
    ///
    /// Outside changes captured beforehand (`before`) normally stay uncommitted, for the
    /// user to commit or discard. Only when the operation changed a file that also had
    /// outside changes are those changes committed first, in a separate commit and exactly
    /// as they were before the operation, so the operation's commit holds only its own
    /// edit. That commit is built on a temporary index, so the user's staging area is left
    /// alone (and, like `git commit-tree`, it does not run commit hooks).
    pub fn commit_operation(&self, touched: &[PathBuf], message: &str, before: &[OutsideChange]) -> Result<OpCommit> {
        let rels: Vec<String> = touched.iter().map(|p| rel_key(&crate::fsutil::rel(&self.root, p))).collect();
        let under_touched = |path: &str| {
            let k = rel_key(path);
            rels.iter().any(|r| !r.is_empty() && (k == *r || k.starts_with(&format!("{r}/"))))
        };
        let candidates: Vec<&OutsideChange> = before.iter().filter(|c| under_touched(&c.path)).collect();
        // Only files the operation actually changed need their outside changes recorded.
        let existing: Vec<&str> =
            candidates.iter().filter(|c| self.root.join(&c.path).is_file()).map(|c| c.path.as_str()).collect();
        let now: std::collections::HashMap<&str, String> =
            existing.iter().copied().zip(self.hash_files(&existing, false)?).collect();
        let overlap: Vec<&OutsideChange> =
            candidates.into_iter().filter(|c| now.get(c.path.as_str()) != c.blob.as_ref()).collect();
        let recorded = if overlap.is_empty() { None } else { Some(self.record(&overlap, message)?) };
        let commit = self.commit_paths(touched, message)?;
        Ok(OpCommit { commit, recorded })
    }

    /// Commit the captured state of `changes` on top of HEAD, using a temporary index.
    fn record(&self, changes: &[&OutsideChange], op_message: &str) -> Result<(String, Vec<String>)> {
        let top = PathBuf::from(self.run(&["rev-parse", "--show-toplevel"])?.trim());
        let prefix = self.prefix()?;
        let tmp = tempfile::tempdir().map_err(Error::io(std::env::temp_dir()))?;
        let index = tmp.path().join("index");
        let head = self.run(&["rev-parse", "--verify", "-q", "HEAD"]).ok().map(|s| s.trim().to_string());
        let git = |args: &[&str], stdin: Option<&str>| self.run_with(&top, args, Some(&index), stdin);
        match &head {
            Some(h) => git(&["read-tree", h], None)?,
            None => git(&["read-tree", "--empty"], None)?,
        };
        let info: String = changes
            .iter()
            .filter_map(|c| c.blob.as_ref().map(|b| format!("100644 {b}\t{prefix}{}\n", c.path)))
            .collect();
        if !info.is_empty() {
            git(&["update-index", "--add", "--index-info"], Some(&info))?;
        }
        let deleted: Vec<String> =
            changes.iter().filter(|c| c.blob.is_none()).map(|c| format!("{prefix}{}", c.path)).collect();
        if !deleted.is_empty() {
            let mut args = vec!["update-index", "--force-remove", "--"];
            args.extend(deleted.iter().map(String::as_str));
            git(&args, None)?;
        }
        let tree = git(&["write-tree"], None)?.trim().to_string();
        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
        let names: Vec<&str> = paths.iter().take(3).map(|p| p.rsplit('/').next().unwrap_or(p)).collect();
        let more = if paths.len() > 3 { format!(" and {} more", paths.len() - 3) } else { String::new() };
        let first_line = op_message.lines().next().unwrap_or_default();
        let msg = format!(
            "Record outside changes to {}{more}\n\nCommitted separately because the next operation ({first_line}) \
             changes the same files.\n\n{}",
            names.join(", "),
            paths.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")
        );
        let mut args = vec!["commit-tree", tree.as_str(), "-m", msg.as_str()];
        if let Some(h) = &head {
            args.extend(["-p", h.as_str()]);
        }
        let commit = git(&args, None)?.trim().to_string();
        let mut args = vec!["update-ref", "-m", "KiCatalog: record outside changes", "HEAD", commit.as_str()];
        if let Some(h) = &head {
            args.push(h.as_str());
        }
        git(&args, None)?;
        let short = self.run(&["rev-parse", "--short", &commit])?.trim().to_string();
        Ok((short, paths))
    }
}
