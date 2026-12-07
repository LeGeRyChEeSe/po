//! Copies of the workspace for a task replayed by other models (`/replay`): the folder as the task
//! found it, one copy of it per model that replays the task, then the result the user keeps put
//! in the workspace.
//!
//! A copy holds the files a project keeps: what `.gitignore` leaves out (builds, dependencies),
//! `.git` and files beyond [`MAX_FILE`] are not copied, and are never touched when a result is
//! put back.

use std::collections::BTreeSet;
use std::path::Path;

/// Beyond this many files, or [`MAX_BYTES`] in all, a workspace is not copied: a replay is then
/// not offered (a copy would take longer than the task).
pub const MAX_FILES: usize = 20_000;
pub const MAX_BYTES: u64 = 256 << 20;
/// A bigger file is neither copied nor compared.
pub const MAX_FILE: u64 = 64 << 20;

/// The files of `root` a copy holds: their path relative to it (with `/`) and their size.
/// `parents`: the ignore files of the folders above count too (the workspace itself; a copy has
/// none above it).
pub fn files(root: &Path, parents: bool) -> Vec<(String, u64)> {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .parents(parents)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut out = Vec::new();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(size) = entry.metadata().map(|m| m.len()) else { continue };
        if size > MAX_FILE {
            continue;
        }
        if let Ok(relative) = entry.path().strip_prefix(root) {
            out.push((relative.to_string_lossy().replace('\\', "/"), size));
        }
    }
    out.sort();
    out
}

/// Copies the files of `from` into `to` (made empty first). Refused beyond [`MAX_FILES`] or
/// [`MAX_BYTES`]. Returns the number of files copied.
pub fn copy(from: &Path, to: &Path, parents: bool) -> Result<usize, String> {
    let list = files(from, parents);
    let bytes: u64 = list.iter().map(|(_, size)| size).sum();
    if list.len() > MAX_FILES || bytes > MAX_BYTES {
        return Err(po_i18n::t!("replica.too_big", files = list.len(), mb = bytes >> 20).to_owned());
    }
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for (path, _) in &list {
        let target = to.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(from.join(path), &target).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(list.len())
}

fn read(root: &Path, path: &str) -> Option<Vec<u8>> {
    std::fs::read(root.join(path)).ok()
}

/// What changed in a file between the task's start and a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    /// Lines added and removed (0 and 0 for a file that is not text).
    pub added: usize,
    pub removed: usize,
    /// The diff, as [`crate::diff::line_diff`] writes it (empty for a file that is not text).
    pub diff: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

/// What `dir` changed from `base`, file by file, in path order. `parents`: as for [`files`], for
/// `dir`.
pub fn changes(base: &Path, dir: &Path, parents: bool, max_lines: usize) -> Vec<Change> {
    let paths: BTreeSet<String> = files(base, false).into_iter().chain(files(dir, parents)).map(|(p, _)| p).collect();
    let mut out = Vec::new();
    for path in paths {
        let (before, after) = (read(base, &path), read(dir, &path));
        if before == after {
            continue;
        }
        let kind = match (&before, &after) {
            (None, _) => ChangeKind::Added,
            (_, None) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        let text = |bytes: &Option<Vec<u8>>| match bytes {
            Some(b) => std::str::from_utf8(b).ok().map(str::to_owned),
            None => Some(String::new()),
        };
        let (diff, added, removed) = match (text(&before), text(&after)) {
            (Some(a), Some(b)) => {
                let diff = crate::diff::line_diff(&a, &b, max_lines).unwrap_or_default();
                let (added, removed) = crate::diff::counts(&diff).unwrap_or((0, 0));
                (diff, added, removed)
            }
            _ => (String::new(), 0, 0),
        };
        out.push(Change { path, kind, added, removed, diff });
    }
    out
}

/// Puts the result of `winner` in `workspace`: each file as `winner` left it where it changed it
/// from `base`, as `base` had it elsewhere - which takes back what another run did in the
/// workspace. `keep` is told of each file about to change (to keep it for an undo). Returns the
/// files written or removed.
pub fn apply(base: &Path, workspace: &Path, winner: &Path, mut keep: impl FnMut(&Path)) -> Result<Vec<String>, String> {
    let paths: BTreeSet<String> = files(base, false)
        .into_iter()
        .chain(files(workspace, true))
        .chain(files(winner, false))
        .map(|(p, _)| p)
        .collect();
    let mut done = Vec::new();
    for path in paths {
        let (before, now, chosen) = (read(base, &path), read(workspace, &path), read(winner, &path));
        let target = if chosen != before { chosen } else { before };
        if now == target {
            continue;
        }
        let at = workspace.join(&path);
        keep(&at);
        match target {
            Some(bytes) => {
                if let Some(parent) = at.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&at, bytes).map_err(|e| format!("{path}: {e}"))?;
            }
            None => std::fs::remove_file(&at).map_err(|e| format!("{path}: {e}"))?,
        }
        done.push(path);
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    #[test]
    fn a_copy_leaves_out_what_the_project_ignores() {
        let dir = tempfile::tempdir().unwrap();
        let (ws, copy_dir) = (dir.path().join("ws"), dir.path().join("copy"));
        write(&ws, ".gitignore", "target/\n");
        write(&ws, "src/main.rs", "fn main() {}\n");
        write(&ws, "target/big.bin", "build output");
        write(&ws, ".git/HEAD", "ref");
        assert_eq!(copy(&ws, &copy_dir, true).unwrap(), 2);
        assert!(copy_dir.join("src/main.rs").exists());
        assert!(!copy_dir.join("target").exists() && !copy_dir.join(".git").exists());
    }

    #[test]
    fn the_result_kept_replaces_what_the_other_run_did() {
        let dir = tempfile::tempdir().unwrap();
        let (ws, base, replica) = (dir.path().join("ws"), dir.path().join("base"), dir.path().join("r1"));
        write(&ws, "a.txt", "one\n");
        write(&ws, "b.txt", "two\n");
        copy(&ws, &base, true).unwrap();
        copy(&base, &replica, false).unwrap();
        // The first run, in the workspace: changes a, adds c.
        write(&ws, "a.txt", "one changed\n");
        write(&ws, "c.txt", "new\n");
        // The replay, in its copy: changes b, removes a, adds d.
        write(&replica, "b.txt", "two replayed\n");
        std::fs::remove_file(replica.join("a.txt")).unwrap();
        write(&replica, "d.txt", "added by the replay\n");

        let seen = changes(&base, &replica, false, 20);
        assert_eq!(seen.iter().map(|c| (c.path.as_str(), c.kind)).collect::<Vec<_>>(), vec![
            ("a.txt", ChangeKind::Deleted),
            ("b.txt", ChangeKind::Modified),
            ("d.txt", ChangeKind::Added)
        ]);
        assert_eq!((seen[1].added, seen[1].removed), (1, 1));

        let mut told = 0;
        let done = apply(&base, &ws, &replica, |_| told += 1).unwrap();
        assert_eq!(told, 4);
        assert_eq!(done, vec!["a.txt", "b.txt", "c.txt", "d.txt"]);
        assert!(!ws.join("a.txt").exists() && !ws.join("c.txt").exists());
        assert_eq!(std::fs::read_to_string(ws.join("b.txt")).unwrap(), "two replayed\n");
        assert_eq!(std::fs::read_to_string(ws.join("d.txt")).unwrap(), "added by the replay\n");
    }
}
