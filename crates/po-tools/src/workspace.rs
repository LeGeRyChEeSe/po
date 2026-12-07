//! Confining paths to the workspace.
//!
//! An agent that runs tools writes to the user's disk. The rule is simple and non-negotiable:
//! every path supplied by the model is resolved, then checked to be under the workspace root.
//! A path that escapes it is denied, not corrected.
//!
//! The tricky part is that resolution must work on a path that **does not exist yet** - we
//! often write a new file. `canonicalize` would fail; so we normalize the components
//! ourselves, which neutralizes `..` before any disk access.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::remote::Remote;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PathError {
    #[error("path {0} escapes the workspace")]
    Escapes(String),
    #[error("absolute path refused: {0}")]
    Absolute(String),
    #[error("empty path")]
    Empty,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
    /// Folders readable in addition to the root, never writable: the user's memory, whose notes
    /// are quoted in the system prompt.
    read_roots: Vec<PathBuf>,
    /// Folders open for writing too, reached by absolute path: Po's own source under Po Labs.
    write_roots: Vec<PathBuf>,
    /// Reading is open everywhere on the machine (the session's agent): the shell reads anything
    /// anyway, and a refusal only sent the model to `cat` and `head`, without line numbers nor
    /// a cut to size (2026-11-29: 185 shell reads outside the project in one session). Writing
    /// stays confined.
    read_anywhere: bool,
    /// A project on another machine: the root is then a local anchor standing for its folder
    /// there, and the tools work through the connection (see [`crate::remote`]).
    remote: Option<Arc<Remote>>,
}

impl Workspace {
    /// Creates a workspace. The root is normalized if it exists, so that the prefix comparison
    /// is not defeated by a symbolic link or a `\\?\` path on Windows.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let root = canonical(root);
        Self { root, read_roots: Vec::new(), write_roots: Vec::new(), read_anywhere: false, remote: None }
    }

    /// Opens reading everywhere (see `read_anywhere`); writing is unchanged.
    pub fn read_everywhere(&mut self) {
        self.read_anywhere = true;
    }

    pub fn reads_everywhere(&self) -> bool {
        self.read_anywhere
    }

    /// The project is on another machine: the root stands for its folder there.
    pub fn set_remote(&mut self, remote: Arc<Remote>) {
        self.remote = Some(remote);
    }

    pub fn remote(&self) -> Option<&Arc<Remote>> {
        self.remote.as_ref()
    }

    /// For a remote project, the connection and the path there that a resolved path stands for.
    pub fn remote_target(&self, path: &Path) -> Option<(Arc<Remote>, String)> {
        let remote = self.remote.as_ref()?;
        Some((remote.clone(), remote.path_of(&self.root, path)))
    }

    /// What the user and the model call the project's folder: the local path, or `label:path`
    /// for a remote one.
    pub fn display_root(&self) -> String {
        match &self.remote {
            Some(remote) => format!("{}:{}", remote.label, remote.root),
            None => self.root.display().to_string(),
        }
    }

    /// A path written for a remote project: `~` expanded, an absolute path under the root made
    /// relative to it. `Err` holds an absolute path elsewhere there (normalized), `None` when it
    /// climbs past `/`.
    fn remote_relative(&self, remote: &Remote, candidate: &str) -> Result<String, Option<String>> {
        let candidate = remote.expand(candidate);
        if !candidate.starts_with('/') {
            return Ok(candidate);
        }
        let normal = crate::remote::normal(&candidate).ok_or(None)?;
        let root = remote.root.trim_end_matches('/');
        if normal == root {
            return Ok(".".into());
        }
        match normal.strip_prefix(&format!("{root}/")) {
            Some(rest) => Ok(rest.to_owned()),
            None => Err(Some(normal)),
        }
    }

    /// Opens a folder outside the workspace for reading and writing, by absolute path.
    pub fn allow_write(&mut self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        let dir = canonical(dir);
        if !self.write_roots.contains(&dir) {
            self.write_roots.push(dir);
        }
    }

    /// Closes a folder opened with [`allow_write`](Self::allow_write).
    pub fn forbid_write(&mut self, dir: &Path) {
        let dir = canonical(dir.to_path_buf());
        self.write_roots.retain(|d| *d != dir);
    }

    /// Allows reading (only) under a folder outside the workspace.
    pub fn allow_read(&mut self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        self.read_roots.push(canonical(dir));
    }

    /// Like [`resolve`](Self::resolve), but also accepts an absolute path located under a folder
    /// opened for reading. `..` is neutralized the same way there.
    pub fn resolve_for_read(&self, candidate: &str) -> Result<PathBuf, PathError> {
        if let Some(remote) = &self.remote {
            let trimmed = candidate.trim();
            return match self.remote_relative(remote, trimmed) {
                Ok(relative) => match self.resolve_relative(Path::new(&relative)) {
                    Err(PathError::Escapes(_)) if self.read_anywhere => {
                        let joined = format!("{}/{relative}", remote.root.trim_end_matches('/'));
                        crate::remote::normal(&joined).map(PathBuf::from).ok_or_else(|| PathError::Escapes(trimmed.to_owned()))
                    }
                    other => other,
                },
                Err(Some(absolute)) if self.read_anywhere => Ok(PathBuf::from(absolute)),
                Err(Some(_)) => Err(PathError::Absolute(trimmed.to_owned())),
                Err(None) => Err(PathError::Escapes(trimmed.to_owned())),
            };
        }
        let owned = simplified(PathBuf::from(native(candidate.trim()).as_ref()));
        let path = owned.as_path();
        if path.is_absolute() || has_windows_prefix(path) {
            let canonical = canonical_existing(path);
            for path in std::iter::once(path).chain(canonical.as_deref()) {
                for root in &self.read_roots {
                    if let Ok(relative) = path.strip_prefix(root) {
                        let inner = Workspace { root: root.clone(), read_roots: Vec::new(), write_roots: Vec::new(), read_anywhere: false, remote: None };
                        return inner.resolve_relative(relative);
                    }
                }
            }
        }
        match self.resolve(candidate) {
            Err(PathError::Absolute(_) | PathError::Escapes(_)) if self.read_anywhere && !is_network(path) => {
                let joined = if path.is_absolute() || has_windows_prefix(path) { path.to_path_buf() } else { self.root.join(path) };
                Ok(lexically_normal(&joined))
            }
            other => other,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The same workspace, rooted at `root` instead (a copy of the project): the folders it may
    /// read or write besides stay the same.
    pub fn moved_to(&self, root: impl Into<PathBuf>) -> Self {
        Self { root: canonical(root.into()), remote: None, ..self.clone() }
    }

    /// Resolves a path relative to the workspace, refusing any escape.
    ///
    /// Absolute paths are refused outright: a model that produces one has either hallucinated
    /// a tree or tried to reach the system. In both cases, refusing is safer than a silent
    /// rewrite.
    pub fn resolve(&self, candidate: &str) -> Result<PathBuf, PathError> {
        let candidate = candidate.trim();
        if candidate.is_empty() {
            return Err(PathError::Empty);
        }

        if let Some(remote) = &self.remote {
            return match self.remote_relative(remote, candidate) {
                Ok(relative) => self.resolve_relative(Path::new(&relative)),
                Err(_) => Err(PathError::Absolute(candidate.to_owned())),
            };
        }
        let owned = simplified(PathBuf::from(native(candidate).as_ref()));
        let path = owned.as_path();
        if path.is_absolute() || has_windows_prefix(path) {
            // An absolute path already under the root is accepted: this is the case of a tool that
            // returns its results as absolute paths and whose output is fed back as is. The roots
            // are canonical; the path is tried as written, then in the same form (`/tmp` is
            // `/private/tmp` on macOS, `RUNNER~1` a long name on Windows): seen on CI, a folder
            // opened for writing refused its own files.
            let canonical = canonical_existing(path);
            for path in std::iter::once(path).chain(canonical.as_deref()) {
                if let Ok(relative) = path.strip_prefix(&self.root) {
                    return self.resolve_relative(relative);
                }
                for root in &self.write_roots {
                    if let Ok(relative) = path.strip_prefix(root) {
                        let inner = Workspace { root: root.clone(), read_roots: Vec::new(), write_roots: Vec::new(), read_anywhere: false, remote: None };
                        return inner.resolve_relative(relative);
                    }
                }
            }
            return Err(PathError::Absolute(candidate.to_owned()));
        }
        self.resolve_relative(path)
    }

    fn resolve_relative(&self, path: &Path) -> Result<PathBuf, PathError> {
        let mut resolved = self.root.clone();
        let mut depth = 0i32;

        for component in path.components() {
            match component {
                Component::Normal(part) => {
                    resolved.push(part);
                    depth += 1;
                }
                Component::ParentDir => {
                    // Going above the root is an escape, even if the following components went back
                    // down: we refuse without trying to compensate.
                    depth -= 1;
                    if depth < 0 {
                        return Err(PathError::Escapes(path.display().to_string()));
                    }
                    resolved.pop();
                }
                Component::CurDir => {}
                // A leading `/`, or a drive prefix in the middle of the path: abnormal.
                Component::RootDir | Component::Prefix(_) => {
                    return Err(PathError::Absolute(path.display().to_string()));
                }
            }
        }

        // Belt and braces: the normalization above is enough, but if the target points outside
        // the root through a symbolic link, the final check catches it. A file still to create
        // is judged by the nearest folder that exists: `link/new.txt`, with `link` leading
        // outside, would otherwise be written there.
        let existing = resolved.ancestors().take_while(|p| p.starts_with(&self.root)).find(|p| p.exists());
        if let Some(Ok(real)) = existing.map(Path::canonicalize)
            && !simplified(real).starts_with(&self.root)
        {
            return Err(PathError::Escapes(path.display().to_string()));
        }
        Ok(resolved)
    }

    /// Displayable path, relative to the root: this is what the user and the model see.
    pub fn display_path(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .display()
            .to_string()
            .replace('\\', "/")
    }
}

/// The canonical form of a path that may not exist yet: its deepest existing folder made
/// canonical, the rest appended. `None` for a path that climbs (`..`) past what exists.
/// On Windows, a path as Git Bash writes it - `/c/Users/…`, what `pwd` prints in the shell a model
/// runs - is `C:/Users/…`: taken as written, it would be a folder `c` at the root of the current
/// drive.
fn native(candidate: &str) -> std::borrow::Cow<'_, str> {
    #[cfg(windows)]
    {
        let bytes = candidate.as_bytes();
        if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && (bytes.len() == 2 || bytes[2] == b'/') {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return format!("{drive}:/{}", candidate.get(3..).unwrap_or("")).into();
        }
    }
    candidate.into()
}

fn canonical_existing(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut rest = Vec::new();
    while !existing.exists() {
        rest.push(existing.file_name()?);
        existing = existing.parent()?;
    }
    let mut out = canonical(existing.to_path_buf());
    out.extend(rest.into_iter().rev());
    Some(out)
}

/// Resolves links, but keeps the usual form of the path: on Windows, `canonicalize` returns
/// `\\?\C:\…`, which no path written by a model or a user starts with. Observed: Po Labs could not
/// read its own source, every absolute path being refused.
/// A network share (`\\server\share`, `//server/share`): never read by reaching it, since that
/// makes Windows contact the server and send credentials.
fn is_network(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let mut chars = text.chars();
    matches!((chars.next(), chars.next()), (Some('\\' | '/'), Some('\\' | '/')))
}

/// `..` and `.` taken away by hand, without the disk.
fn lexically_normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

pub fn canonical(path: PathBuf) -> PathBuf {
    simplified(path.canonicalize().unwrap_or(path))
}

/// `\\?\C:\dir` → `C:\dir`; `\\?\UNC\server\share` → `\\server\share`; anything else unchanged.
pub fn simplified(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

fn has_windows_prefix(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(_)))
}

#[cfg(test)]
mod tests {

    /// Seen on 2026-12-07: a model learned its folder from `pwd` in Git Bash and wrote there.
    #[cfg(windows)]
    #[test]
    fn a_git_bash_path_is_the_windows_one() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path());
        let root = ws.root().to_string_lossy().replace('\\', "/");
        let (drive, rest) = root.split_once(":/").unwrap();
        let bash = format!("/{}/{rest}/out.txt", drive.to_lowercase());
        assert_eq!(ws.resolve(&bash).unwrap(), ws.root().join("out.txt"));
        assert_eq!(native("/usr/bin"), "/usr/bin", "not a drive: left as it is");
    }
    use super::*;

    /// The path the model writes goes through a link (`/tmp` → `/private/tmp` on macOS): the
    /// opened folder, kept canonical, must still recognize its files, new ones included.
    #[cfg(unix)]
    #[test]
    fn a_path_through_a_link_reaches_an_opened_folder() {
        let (_dir, mut ws) = workspace();
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ws.allow_write(&link);
        ws.allow_read(&link);
        for file in ["a.txt", "new/b.txt"] {
            let through = link.join(file).display().to_string();
            assert!(ws.resolve(&through).is_ok(), "{through}");
            assert!(ws.resolve_for_read(&through).is_ok(), "{through}");
        }
        assert!(ws.resolve(&base.path().join("elsewhere.txt").display().to_string()).is_err());
    }

    #[test]
    fn an_absolute_path_written_plainly_reaches_an_opened_folder() {
        let (dir, mut ws) = workspace();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("a.rs"), "x").unwrap();
        ws.allow_write(other.path());
        // The form a model writes: neither canonical nor with a `\\?\` prefix, and with `/`.
        let plain = simplified(other.path().canonicalize().unwrap()).join("a.rs");
        let slashed = plain.display().to_string().replace('\\', "/");
        for candidate in [plain.display().to_string(), slashed] {
            assert!(ws.resolve(&candidate).is_ok(), "{candidate}");
            assert!(ws.resolve_for_read(&candidate).is_ok(), "{candidate}");
        }
        let root_file = simplified(dir.path().canonicalize().unwrap()).join("b.rs");
        assert!(ws.resolve(&root_file.display().to_string()).is_ok(), "the workspace root too");
    }

    #[test]
    fn verbatim_prefixes_are_dropped() {
        assert_eq!(simplified(PathBuf::from(r"\\?\C:\a\b")), PathBuf::from(r"C:\a\b"));
        assert_eq!(simplified(PathBuf::from(r"\\?\UNC\srv\share")), PathBuf::from(r"\\srv\share"));
        assert_eq!(simplified(PathBuf::from("/home/a")), PathBuf::from("/home/a"));
    }

    fn workspace() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path());
        (dir, ws)
    }

    #[test]
    fn a_simple_relative_path_is_accepted() {
        let (_dir, ws) = workspace();
        let resolved = ws.resolve("src/main.rs").unwrap();
        assert!(resolved.starts_with(ws.root()));
        assert!(resolved.ends_with("main.rs"));
    }

    #[test]
    fn going_up_out_of_the_root_is_refused() {
        let (_dir, ws) = workspace();
        for attempt in ["../secret", "../../etc/passwd", "src/../../outside"] {
            assert!(
                matches!(ws.resolve(attempt), Err(PathError::Escapes(_))),
                "{attempt} should be refused"
            );
        }
    }

    #[test]
    fn a_compensated_climb_is_still_refused() {
        let (_dir, ws) = workspace();
        // `../root/file` would end up in the right place by chance; we refuse anyway, because
        // accepting would force us to reason about the root's name.
        assert!(ws.resolve("../other/../file").is_err());
    }

    #[test]
    fn an_internal_climb_is_accepted() {
        let (_dir, ws) = workspace();
        let resolved = ws.resolve("src/module/../main.rs").unwrap();
        assert!(resolved.ends_with("src/main.rs") || resolved.ends_with("src\\main.rs"));
    }

    #[test]
    fn the_current_dir_component_is_neutral() {
        let (_dir, ws) = workspace();
        assert_eq!(ws.resolve("./src/./main.rs").unwrap(), ws.resolve("src/main.rs").unwrap());
    }

    #[test]
    fn an_absolute_path_outside_the_root_is_refused() {
        let (_dir, ws) = workspace();
        let absolute = if cfg!(windows) { "C:\\Windows\\System32" } else { "/etc/passwd" };
        assert!(matches!(ws.resolve(absolute), Err(PathError::Absolute(_))));
    }

    #[test]
    fn an_absolute_path_under_the_root_is_accepted() {
        let (_dir, ws) = workspace();
        let absolute = ws.root().join("src").join("main.rs");
        let resolved = ws.resolve(&absolute.display().to_string()).unwrap();
        assert_eq!(resolved, absolute);
    }

    #[test]
    fn an_empty_path_is_refused() {
        let (_dir, ws) = workspace();
        assert_eq!(ws.resolve(""), Err(PathError::Empty));
        assert_eq!(ws.resolve("   "), Err(PathError::Empty));
    }

    #[test]
    fn a_nonexistent_file_still_resolves() {
        let (_dir, ws) = workspace();
        // Essential: we write new files, `canonicalize` would fail here.
        assert!(ws.resolve("new/folder/file.txt").is_ok());
    }

    #[test]
    fn a_new_file_under_a_link_leading_outside_is_refused() {
        let (dir, ws) = workspace();
        let outside = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        // A directory junction on Windows needs no privilege, unlike a symbolic link.
        #[cfg(windows)]
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(outside.path(), &link).is_ok();
        if !made {
            return;
        }
        assert!(matches!(ws.resolve("link/new.txt"), Err(PathError::Escapes(_))));
        assert!(matches!(ws.resolve("link/deeper/new.txt"), Err(PathError::Escapes(_))));
        assert!(ws.resolve("inside/new.txt").is_ok());
    }

    #[test]
    fn the_displayed_path_is_relative_with_forward_slashes() {
        let (_dir, ws) = workspace();
        let resolved = ws.resolve("src/main.rs").unwrap();
        assert_eq!(ws.display_path(&resolved), "src/main.rs");
    }

    #[test]
    fn reading_everywhere_opens_outside_paths_for_reading_only() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let outside = other.path().join("notes.txt");
        let mut ws = Workspace::new(dir.path());
        let shown = outside.display().to_string();
        assert!(ws.resolve_for_read(&shown).is_err(), "closed by default");
        ws.read_everywhere();
        assert_eq!(ws.resolve_for_read(&shown).unwrap(), outside);
        assert!(ws.resolve_for_read("../x/../y.txt").unwrap().ends_with("y.txt"));
        assert!(ws.resolve(&shown).is_err(), "writing stays confined");
        // A share as Windows names it (on Linux, backslashes are a file name's own characters).
        #[cfg(windows)]
        assert!(ws.resolve_for_read(r"\\server\share\a.txt").is_err(), "a share is never reached");
        assert!(ws.resolve_for_read("//server/share/a.txt").is_err(), "a share is never reached");
    }
}