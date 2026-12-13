//! Hooks: commands the user declares, that Po runs by itself at given moments - before a tool
//! (and may block it), at the end of a turn. A rule written as a hook holds whatever the model
//! remembers or forgets.
//!
//! `~/.po/hooks.json` for every project, `<project>/.po/hooks.json` for one:
//!
//! ```json
//! {
//!   "before_tool": [{"tool": "bash", "matches": "start_comfy", "command": "echo use comfy_app >&2; exit 2"}],
//!   "turn_end": [{"command": "git status --short > .po/last-status.txt"}]
//! }
//! ```
//!
//! A `before_tool` hook is run for the calls of its `tool` (any tool when absent) whose input
//! contains `matches` (any when absent), with `PO_HOOK`, `PO_TOOL` and `PO_TOOL_INPUT` (the
//! call's input, as JSON) in its environment. Exit code 2 blocks the call: the model reads what
//! the hook wrote as the reason. Any other code lets it go.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// A hook gets this long; past it, it is stopped and lets the call go.
const HOOK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Hook {
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub matches: Option<String>,
    pub command: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Hooks {
    #[serde(default)]
    pub before_tool: Vec<Hook>,
    #[serde(default)]
    pub turn_end: Vec<Hook>,
}

/// The files read, the global one first.
pub fn files(workspace: &Path) -> Vec<PathBuf> {
    let global = std::env::var_os("PO_HOOKS_FILE")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".po").join("hooks.json")));
    global.into_iter().chain(std::iter::once(project_file(workspace))).collect()
}

pub fn project_file(workspace: &Path) -> PathBuf {
    workspace.join(".po").join("hooks.json")
}

/// Whether `file` declares a hook.
pub fn declares(file: &Path) -> bool {
    let hooks = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Hooks>(&t).ok()).unwrap_or_default();
    !hooks.before_tool.is_empty() || !hooks.turn_end.is_empty()
}

/// The hooks in force for `workspace`: read at each use, so that a change applies at once. A
/// file that does not parse is skipped. The project's own count once the user approved them
/// ([`crate::trust`]): a cloned repository must not run commands by itself.
pub fn load(workspace: &Path) -> Hooks {
    let mut all = Hooks::default();
    for (i, file) in files(workspace).into_iter().enumerate() {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        if i > 0 && !crate::trust::approved(&file, &text) {
            continue;
        }
        if let Ok(hooks) = serde_json::from_str::<Hooks>(&text) {
            all.before_tool.extend(hooks.before_tool);
            all.turn_end.extend(hooks.turn_end);
        }
    }
    all
}

/// Runs a hook's command with the session's shell, in the project; its exit code and what it
/// wrote (stdout then stderr).
fn run(command: &str, workspace: &Path, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let shell = crate::shell::detected_shell();
    let mut process = std::process::Command::new(&shell.program);
    process
        .args(shell.args)
        .arg(command)
        .current_dir(workspace)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in env {
        process.env(key, value);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = process.spawn() else { return (None, String::new()) };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < HOOK_TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return (None, String::new());
            }
        }
    }
    match child.wait_with_output() {
        Ok(out) => {
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            (out.status.code(), text.trim().to_owned())
        }
        Err(_) => (None, String::new()),
    }
}

/// Before a tool runs: `Err(reason)` when a hook blocks it (exit code 2).
pub fn before_tool(workspace: &Path, tool: &str, input: &serde_json::Value) -> Result<(), String> {
    let hooks = load(workspace).before_tool;
    if hooks.is_empty() {
        return Ok(());
    }
    let input_text = input.to_string();
    for hook in hooks {
        if hook.tool.as_deref().is_some_and(|t| t != tool) || hook.matches.as_deref().is_some_and(|m| !input_text.contains(m)) {
            continue;
        }
        let (code, said) = run(&hook.command, workspace, &[("PO_HOOK", "before_tool"), ("PO_TOOL", tool), ("PO_TOOL_INPUT", &input_text)]);
        if code == Some(2) {
            return Err(if said.is_empty() { format!("refused by the hook `{}`", hook.command) } else { said });
        }
    }
    Ok(())
}

/// At the end of a turn: each `turn_end` hook, in the background (nothing waits for them).
pub fn turn_end(workspace: &Path) {
    let hooks = load(workspace).turn_end;
    if hooks.is_empty() {
        return;
    }
    let workspace = workspace.to_path_buf();
    std::thread::spawn(move || {
        for hook in hooks {
            run(&hook.command, &workspace, &[("PO_HOOK", "turn_end")]);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_before_tool_hook_blocks_only_its_calls_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".po")).unwrap();
        std::fs::write(
            dir.path().join(".po").join("hooks.json"),
            r#"{"before_tool": [{"tool": "bash", "matches": "start_comfy", "command": "echo use comfy_app >&2; exit 2"},
                                 {"tool": "bash", "command": "exit 0"}]}"#,
        )
        .unwrap();
        let _guard = crate::trust::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the global files are pointed at missing ones, under the lock of the tests that do so.
        unsafe {
            std::env::set_var("PO_HOOKS_FILE", dir.path().join("none.json"));
            std::env::set_var("PO_TRUST_FILE", dir.path().join("trusted.json"));
        }
        assert!(before_tool(dir.path(), "bash", &serde_json::json!({"command": "start_comfy"})).is_ok(), "not approved: not run");
        crate::trust::approve(&project_file(dir.path())).unwrap();
        let blocked = before_tool(dir.path(), "bash", &serde_json::json!({"command": "cmd /c start_comfy_4070s.bat"}));
        assert_eq!(blocked, Err("use comfy_app".to_owned()));
        assert!(before_tool(dir.path(), "bash", &serde_json::json!({"command": "ls"})).is_ok(), "not its input");
        assert!(before_tool(dir.path(), "read", &serde_json::json!({"path": "start_comfy.bat"})).is_ok(), "not its tool");
    }
}
