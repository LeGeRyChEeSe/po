//! A project on another machine: its files and its commands are reached through a connection
//! (SSH), the tools working there as they would here.
//!
//! The session keeps a local folder as its root (the *anchor*, under Po's data): what the tools
//! resolve under it stands for the same path under the remote root, and an absolute POSIX path
//! (`/etc/os-release`) stands for itself on the remote machine. Everything goes through one
//! primitive, [`RemoteHost::exec`]: a script run by `/bin/sh` there, with what it prints back.
//! Plain POSIX commands are enough for every file operation, so a server without SFTP (Dropbear,
//! as on a Raspberry Pi) works the same.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

/// What a script printed and how it ended.
#[derive(Debug, Default, Clone)]
pub struct ExecOutput {
    /// Exit status; `None` when the connection gave none (killed, dropped).
    pub status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Stopped at the time limit (what it started is killed).
    pub timed_out: bool,
}

impl ExecOutput {
    pub fn success(&self) -> bool {
        self.status == Some(0) && !self.timed_out
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// A connection to a machine that runs scripts.
#[async_trait]
pub trait RemoteHost: Send + Sync {
    /// Runs `script` with `/bin/sh` on the machine, `stdin` given to it. Past `timeout`, what it
    /// started is killed and the output so far returned with `timed_out`. What it prints goes to
    /// `live` as it comes. A dropped future kills it too.
    async fn exec(
        &self,
        script: &str,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        live: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> std::io::Result<ExecOutput>;
}

/// A remote project, as the tools see it.
pub struct Remote {
    pub host: Arc<dyn RemoteHost>,
    /// Where the project is, absolute (links resolved).
    pub root: String,
    /// The home folder there (`~`).
    pub home: String,
    /// `user@host`, or the `~/.ssh/config` alias: how the user names it.
    pub label: String,
    /// How the session was opened (`ssh://user@host:port/path`).
    pub uri: String,
    /// The system there, as `uname -sm` says it (`Linux aarch64`).
    pub system: String,
    /// The shell commands run with (`bash`, or `sh`).
    pub shell: String,
    /// `rg` is there: searches go through it.
    pub rg: bool,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").field("uri", &self.uri).field("root", &self.root).finish_non_exhaustive()
    }
}

/// Short calls (a file, a folder): a slow network is waited for, not forever.
const FILE_TIMEOUT: Duration = Duration::from_secs(60);

/// A word for `/bin/sh`, quoted whatever it holds.
pub fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// A POSIX path with `.` and `..` worked out (`None` when it climbs past `/`).
pub fn normal(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(format!("/{}", parts.join("/")))
}

/// What a file is, there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Missing,
    File(u64),
    Dir,
}

impl Remote {
    /// The remote path a resolved path stands for: under the anchor, the same place under the
    /// root; otherwise the path itself (an absolute POSIX path, kept as written).
    pub fn path_of(&self, anchor: &Path, path: &Path) -> String {
        match path.strip_prefix(anchor) {
            Ok(rest) => {
                let rest = rest.to_string_lossy().replace('\\', "/");
                if rest.is_empty() { self.root.clone() } else { format!("{}/{rest}", self.root.trim_end_matches('/')) }
            }
            Err(_) => path.to_string_lossy().replace('\\', "/"),
        }
    }

    /// `~` and `~/x` as the home folder there.
    pub fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.home.trim_end_matches('/'))
        } else {
            path.to_owned()
        }
    }

    async fn run(&self, script: &str, stdin: Option<Vec<u8>>) -> std::io::Result<ExecOutput> {
        self.host.exec(script, stdin, FILE_TIMEOUT, None).await
    }

    pub async fn kind(&self, path: &str) -> std::io::Result<Kind> {
        let p = quote(path);
        let out = self
            .run(&format!("if [ -d {p} ]; then echo d; elif [ -e {p} ]; then echo f; wc -c < {p}; else echo n; fi"), None)
            .await?;
        let text = out.stdout_text();
        let mut lines = text.lines();
        Ok(match lines.next().map(str::trim) {
            Some("d") => Kind::Dir,
            Some("f") => Kind::File(lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0)),
            Some("n") => Kind::Missing,
            _ => return Err(failure(&out)),
        })
    }

    pub async fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        let out = self.run(&format!("cat -- {}", quote(path)), None).await?;
        if out.success() {
            Ok(out.stdout)
        } else if out.stderr_text().contains("No such file") {
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, out.stderr_text()))
        } else {
            Err(failure(&out))
        }
    }

    /// Writes a file under the root (its folders made), refused when the folder it lands in leads
    /// outside the root through a link. The file keeps its rights when it existed.
    pub async fn write(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let script = format!(
            "p={p}; d=$(dirname -- \"$p\"); mkdir -p -- \"$d\" || exit 1; r=$(cd -- \"$d\" && pwd -P) || exit 1; \
             case \"$r/\" in {root}/*) ;; *) echo 'outside the project (a link leads out)' >&2; exit 3;; esac; \
             cat > \"$p\"",
            p = quote(path),
            root = quote(self.root.trim_end_matches('/')),
        );
        let out = self.run(&script, Some(bytes.to_vec())).await?;
        if out.success() { Ok(()) } else { Err(failure(&out)) }
    }

    pub async fn remove(&self, path: &str) -> std::io::Result<()> {
        let out = self.run(&format!("rm -f -- {}", quote(path)), None).await?;
        if out.success() { Ok(()) } else { Err(failure(&out)) }
    }

    /// A folder's entries, folders ending with `/`, hidden ones included.
    pub async fn list(&self, path: &str) -> std::io::Result<Vec<String>> {
        let script = format!(
            "cd -- {} || exit 2; for f in * .[!.]* ..?*; do [ -e \"$f\" ] || [ -L \"$f\" ] || continue; \
             if [ -d \"$f\" ]; then printf '%s/\\n' \"$f\"; else printf '%s\\n' \"$f\"; fi; done",
            quote(path)
        );
        let out = self.run(&script, None).await?;
        if !out.success() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, out.stderr_text()));
        }
        Ok(out.stdout_text().lines().map(str::to_owned).collect())
    }

    /// The files under `dir`, relative to it: what `.gitignore` hides left out (with `rg`), the
    /// dependency and build folders always. At most `cap` of them; `true` when cut.
    pub async fn files(&self, dir: &str, skip: &[&str], cap: usize) -> std::io::Result<(Vec<String>, bool)> {
        let script = if self.rg {
            let globs: String = skip.iter().map(|d| format!(" -g {}", quote(&format!("!{d}/")))).collect();
            format!("cd -- {} || exit 2; rg --files --no-messages{globs} | head -n {}", quote(dir), cap + 1)
        } else {
            let prune: Vec<String> = skip.iter().chain(&[".*"]).map(|d| format!("-name {}", quote(d))).collect();
            format!(
                "cd -- {} || exit 2; find . -mindepth 1 \\( {} \\) -prune -o -type f -print 2>/dev/null | sed 's|^\\./||' | head -n {}",
                quote(dir),
                prune.join(" -o "),
                cap + 1
            )
        };
        let out = self.host.exec(&script, None, Duration::from_secs(30), None).await?;
        if out.status == Some(2) {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, out.stderr_text()));
        }
        let mut files: Vec<String> = out.stdout_text().lines().map(str::to_owned).collect();
        let cut = files.len() > cap;
        files.truncate(cap);
        Ok((files, cut))
    }

    /// Lines matching `pattern` under `target` (a folder or a file), as `path:line:text`, paths
    /// relative to the root when under it. At most `limit` lines; `true` when cut.
    pub async fn grep(
        &self,
        target: &str,
        pattern: &str,
        glob: Option<&str>,
        ignore_case: bool,
        skip: &[&str],
        limit: usize,
    ) -> std::io::Result<(Vec<String>, bool)> {
        let root = quote(&self.root);
        let shown = target.strip_prefix(&format!("{}/", self.root.trim_end_matches('/'))).map(str::to_owned);
        let what = match (&shown, target == self.root) {
            // Always a path: without one, `rg` searches its standard input when it is not a terminal (over SSH).
            (_, true) => " -- .".to_owned(),
            (Some(rel), _) => format!(" -- {}", quote(rel)),
            (None, _) => format!(" -- {}", quote(target)),
        };
        let script = if self.rg {
            let mut flags = String::from("-n --no-heading --with-filename --color never --no-messages -M 400 --max-columns-preview");
            if ignore_case {
                flags.push_str(" -i");
            }
            for d in skip {
                flags.push_str(&format!(" -g {}", quote(&format!("!{d}/"))));
            }
            if let Some(glob) = glob {
                flags.push_str(&format!(" -g {}", quote(glob)));
            }
            format!("cd -- {root} || exit 2; rg {flags} -e {}{what} | head -n {}", quote(pattern), limit + 1)
        } else {
            let mut flags = String::from("-rnIE");
            if ignore_case {
                flags.push('i');
            }
            for d in skip {
                flags.push_str(&format!(" --exclude-dir={}", quote(d)));
            }
            if let Some(glob) = glob {
                flags.push_str(&format!(" --include={}", quote(glob.rsplit('/').next().unwrap_or(glob))));
            }
            format!("cd -- {root} || exit 2; grep {flags} -e {}{what} 2>/dev/null | sed 's|^\\./||' | head -n {}", quote(pattern), limit + 1)
        };
        let out = self.host.exec(&script, None, Duration::from_secs(60), None).await?;
        if out.status == Some(2) && out.stdout.is_empty() {
            let why = out.stderr_text();
            if !why.is_empty() {
                return Err(std::io::Error::other(why));
            }
        }
        let mut lines: Vec<String> = out.stdout_text().lines().map(|l| l.strip_prefix("./").unwrap_or(l).to_owned()).collect();
        let cut = lines.len() > limit;
        lines.truncate(limit);
        Ok((lines, cut))
    }

    /// A command of the `bash` tool: from the root, with the user's login environment (their
    /// `PATH`, as in a terminal there). Its input is empty, as locally: `rg pattern` with no
    /// folder would otherwise search the connection's input rather than the folder.
    pub fn command_script(&self, command: &str) -> String {
        let inner = format!("cd -- {} || exit 1\n{command}", quote(&self.root));
        if self.shell == "bash" { format!("exec bash -lc {} < /dev/null", quote(&inner)) } else { format!("exec < /dev/null\n{inner}") }
    }

    /// How the `bash` tool's shell is described to the model.
    pub fn shell_description(&self) -> String {
        format!(
            "{} on {} ({}, reached over SSH from the user's PC): POSIX syntax, the project's own tools there",
            self.shell, self.system, self.label
        )
    }

    /// Writes or removes a file from outside an async task (undoing a turn).
    pub fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(Arc<Remote>) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>> + Send + 'static,
    ) -> Option<T> {
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let me = self.clone();
        std::thread::spawn(move || handle.block_on(work(me))).join().ok()
    }
}

fn failure(out: &ExecOutput) -> std::io::Error {
    let why = out.stderr_text();
    if out.timed_out {
        std::io::Error::new(std::io::ErrorKind::TimedOut, "the remote machine did not answer in time")
    } else if why.is_empty() {
        std::io::Error::other(format!("failed on the remote machine (code {:?})", out.status))
    } else {
        std::io::Error::other(why)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A remote machine played by the local shell (Git Bash on Windows): the scripts the tools
    /// send run for real, in a temporary folder standing for the remote root.
    pub struct LocalSh;

    #[async_trait]
    impl RemoteHost for LocalSh {
        async fn exec(
            &self,
            script: &str,
            stdin: Option<Vec<u8>>,
            timeout: Duration,
            _live: Option<tokio::sync::mpsc::UnboundedSender<String>>,
        ) -> std::io::Result<ExecOutput> {
            use tokio::io::AsyncWriteExt;
            let shell = crate::shell::detected_shell();
            let mut child = tokio::process::Command::new(&shell.program)
                .arg("-c")
                .arg(script)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            let mut input = child.stdin.take().unwrap();
            let bytes = stdin.unwrap_or_default();
            tokio::spawn(async move {
                let _ = input.write_all(&bytes).await;
            });
            match tokio::time::timeout(timeout, child.wait_with_output()).await {
                Ok(out) => {
                    let out = out?;
                    Ok(ExecOutput { status: out.status.code().map(|c| c as u32), stdout: out.stdout, stderr: out.stderr, timed_out: false })
                }
                Err(_) => Ok(ExecOutput { timed_out: true, ..ExecOutput::default() }),
            }
        }
    }

    /// A POSIX shell is there to play the remote machine (Git Bash on Windows).
    pub fn posix_shell() -> bool {
        crate::shell::detected_shell().description.contains("bash")
    }

    /// The root as the local POSIX shell writes it (`/d/tmp/x` under Git Bash).
    pub fn sh_path(path: &Path) -> String {
        let text = path.to_string_lossy().replace('\\', "/");
        match text.as_bytes() {
            [drive, b':', ..] if cfg!(windows) => format!("/{}{}", (*drive as char).to_ascii_lowercase(), &text[2..]),
            _ => text,
        }
    }

    pub fn remote_at(dir: &Path) -> Arc<Remote> {
        let root = sh_path(&dir.canonicalize().unwrap_or(dir.to_path_buf()));
        let root = root.trim_start_matches("//?/").to_owned();
        let root = sh_path(Path::new(&root));
        Arc::new(Remote {
            host: Arc::new(LocalSh),
            root,
            home: "/home/test".into(),
            label: "test@local".into(),
            uri: "ssh://test@local/x".into(),
            system: "Linux x86_64".into(),
            shell: "sh".into(),
            rg: false,
        })
    }

    #[test]
    fn a_word_survives_any_quote() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote("a b"), "'a b'");
    }

    #[test]
    fn dots_are_worked_out_and_climbing_past_the_top_is_refused() {
        assert_eq!(normal("/home/k/../k/./x").as_deref(), Some("/home/k/x"));
        assert_eq!(normal("/a/b/").as_deref(), Some("/a/b"));
        assert_eq!(normal("/../etc"), None);
    }

    #[test]
    fn a_resolved_path_stands_for_the_same_place_under_the_remote_root() {
        let remote = Remote {
            host: Arc::new(LocalSh),
            root: "/home/alex/bots".into(),
            home: "/home/alex".into(),
            label: "alex@pi".into(),
            uri: "ssh://alex@pi/home/alex/bots".into(),
            system: "Linux aarch64".into(),
            shell: "bash".into(),
            rg: true,
        };
        let anchor = Path::new(if cfg!(windows) { r"C:\po\remote\pi" } else { "/po/remote/pi" });
        assert_eq!(remote.path_of(anchor, &anchor.join("src").join("main.rs")), "/home/alex/bots/src/main.rs");
        assert_eq!(remote.path_of(anchor, anchor), "/home/alex/bots");
        assert_eq!(remote.path_of(anchor, Path::new("/etc/os-release")), "/etc/os-release");
        assert_eq!(remote.expand("~/x"), "/home/alex/x");
        let script = remote.command_script("ls");
        assert!(script.starts_with("exec bash -lc 'cd -- '\\''/home/alex/bots'\\'' || exit 1") && script.ends_with("< /dev/null"), "{script}");
    }
}

#[cfg(test)]
mod through_tools {
    use super::tests::{posix_shell, remote_at};
    use crate::Tool;
    use crate::fs::{EditTool, ListTool, ReadTool, WriteTool};
    use crate::search::{GlobTool, GrepTool};
    use crate::shell::BashTool;
    use crate::{ToolContext, Workspace};
    use serde_json::json;

    /// The tools of a remote project work there: written, changed, read, listed, found and run in
    /// the remote root, nothing left in the local anchor.
    #[tokio::test]
    async fn the_tools_work_in_the_remote_folder_and_never_in_the_anchor() {
        if !posix_shell() {
            return;
        }
        let there = tempfile::tempdir().unwrap();
        let anchor = tempfile::tempdir().unwrap();
        let remote = remote_at(there.path());
        let root = remote.root.clone();
        let mut workspace = Workspace::new(anchor.path());
        workspace.read_everywhere();
        workspace.set_remote(remote);
        let ctx = ToolContext::new(workspace);

        let wrote = WriteTool.run("w", json!({"path": "src/a.txt", "content": "one\ntwo\n"}), &ctx).await;
        assert!(!wrote.is_error, "{}", wrote.content);
        assert_eq!(std::fs::read_to_string(there.path().join("src/a.txt")).unwrap(), "one\ntwo\n");
        assert!(!anchor.path().join("src").exists(), "nothing written in the anchor");

        let edited = EditTool.run("e", json!({"path": "src/a.txt", "old": "two", "new": "deux"}), &ctx).await;
        assert!(!edited.is_error, "{}", edited.content);
        let read = ReadTool.run("r", json!({"path": format!("{root}/src/a.txt")}), &ctx).await;
        assert!(read.content.contains("     2\tdeux"), "{}", read.content);

        let listed = ListTool.run("l", json!({}), &ctx).await;
        assert_eq!(listed.content, "src/");
        let globbed = GlobTool.run("g", json!({"pattern": "**/*.txt"}), &ctx).await;
        assert_eq!(globbed.content, "src/a.txt");
        let found = GrepTool.run("g", json!({"pattern": "de+ux"}), &ctx).await;
        assert_eq!(found.content, "src/a.txt:2:deux");

        let ran = BashTool.run("b", json!({"command": "cat src/a.txt | wc -l"}), &ctx).await;
        assert_eq!(ran.content.trim(), "2", "commands run from the remote root");

        let outside = WriteTool.run("w", json!({"path": "/etc/passwd", "content": "x"}), &ctx).await;
        assert!(outside.is_error && outside.content.contains("absolute"), "{}", outside.content);
        let missing = ReadTool.run("r", json!({"path": "nope.txt"}), &ctx).await;
        assert!(missing.is_error && missing.content.contains("not found"), "{}", missing.content);
    }
}
