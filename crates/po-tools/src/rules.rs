//! Lasting permission rules: what is always allowed without asking, what is always refused -
//! `~/.po/permissions.json` for every project, `<project>/.po/permissions.json` for one:
//!
//! ```json
//! {"allow": ["bash:cargo test*", "bash:git status*", "edit:src/*"], "deny": ["bash:rm -rf*"]}
//! ```
//!
//! A rule is `tool` (every call of it) or `tool:pattern`, the pattern matched against the call's
//! command, path or query, `*` standing for anything. A refusal wins over an allowance.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rules {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

/// The global file, then the project's.
pub fn files(workspace: &Path) -> Vec<PathBuf> {
    let global = std::env::var_os("PO_PERMISSIONS_FILE")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".po").join("permissions.json")));
    global.into_iter().chain(std::iter::once(project_file(workspace))).collect()
}

pub fn project_file(workspace: &Path) -> PathBuf {
    workspace.join(".po").join("permissions.json")
}

fn read(file: &Path) -> Rules {
    std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Whether `file` allows something.
pub fn allows(file: &Path) -> bool {
    !read(file).allow.is_empty()
}

/// Every rule in force, read at each use: a change applies at once. What the project's file allows
/// counts once the user approved it ([`crate::trust`]); what it refuses always does.
pub fn load(workspace: &Path) -> Rules {
    let mut all = Rules::default();
    for (i, file) in files(workspace).into_iter().enumerate() {
        let rules = read(&file);
        if i == 0 || std::fs::read_to_string(&file).is_ok_and(|t| crate::trust::approved(&file, &t)) {
            all.allow.extend(rules.allow);
        }
        all.deny.extend(rules.deny);
    }
    all
}

/// Adds a rule to the project's file (`allow` or `deny`).
pub fn add(workspace: &Path, deny: bool, rule: &str) -> Result<PathBuf, String> {
    let rule = rule.trim();
    if rule.is_empty() {
        return Err("give the rule: tool or tool:pattern".to_owned());
    }
    let file = project_file(workspace);
    // The user's own rule, typed: approved with the file, unless it already waited for them.
    let waiting = crate::trust::pending(workspace).contains(&file);
    let mut rules = read(&file);
    let list = if deny { &mut rules.deny } else { &mut rules.allow };
    if !list.iter().any(|r| r == rule) {
        list.push(rule.to_owned());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, serde_json::to_string_pretty(&rules).map_err(|e| e.to_string())? + "\n").map_err(|e| e.to_string())?;
    if !waiting {
        crate::trust::approve(&file)?;
    }
    Ok(file)
}

/// A rule as Po reads it: `tool` or `tool:pattern`. `tool(pattern)`, written as other agents do,
/// is put in that form - kept as typed, it never matched anything. `None`: not a rule.
pub fn normal(rule: &str) -> Option<String> {
    let rule = rule.trim();
    let (tool, pattern) = match (rule.split_once(':'), rule.strip_suffix(')').and_then(|r| r.split_once('('))) {
        (Some((tool, pattern)), _) if !tool.contains('(') => (tool.trim(), Some(pattern.trim())),
        (_, Some((tool, pattern))) => (tool.trim(), Some(pattern.trim())),
        _ => (rule, None),
    };
    let valid = !tool.is_empty() && tool.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    match pattern {
        _ if !valid => None,
        Some("") => None,
        Some(pattern) => Some(format!("{tool}:{pattern}")),
        None => Some(tool.to_owned()),
    }
}

/// Takes a rule out of the files that hold it, allowed or refused: those files.
pub fn remove(workspace: &Path, rule: &str) -> Result<Vec<PathBuf>, String> {
    let typed = rule.trim();
    let normal = normal(typed);
    let mut changed = Vec::new();
    let waiting = crate::trust::pending(workspace);
    for file in files(workspace) {
        let mut rules = read(&file);
        let before = rules.allow.len() + rules.deny.len();
        let keep = |r: &String| r != typed && Some(r) != normal.as_ref();
        rules.allow.retain(keep);
        rules.deny.retain(keep);
        if rules.allow.len() + rules.deny.len() < before {
            std::fs::write(&file, serde_json::to_string_pretty(&rules).map_err(|e| e.to_string())? + "\n").map_err(|e| e.to_string())?;
            if file == project_file(workspace) && !waiting.contains(&file) {
                crate::trust::approve(&file)?;
            }
            changed.push(file);
        }
    }
    Ok(changed)
}

/// What a rule is matched against: the call's command, path, pattern or query.
fn subject(input: &serde_json::Value) -> String {
    ["command", "path", "pattern", "query", "url"]
        .iter()
        .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// `*` stands for anything, everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
    }
    true
}

fn matches(rule: &str, tool: &str, subject: &str) -> bool {
    match rule.split_once(':') {
        Some((t, pattern)) => t.trim() == tool && glob(pattern.trim(), subject),
        None => rule.trim() == tool,
    }
}

/// What the rules decide for this call: `Some(Deny)`, `Some(Allow)`, or `None` (the tool's own
/// rule applies).
pub fn decide(workspace: &Path, tool: &str, input: &serde_json::Value) -> Option<po_core::tool::Permission> {
    let rules = load(workspace);
    let subject = subject(input);
    if rules.deny.iter().any(|r| matches(r, tool, &subject)) {
        return Some(po_core::tool::Permission::Deny);
    }
    rules.allow.iter().any(|r| matches(r, tool, &subject)).then_some(po_core::tool::Permission::Allow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_core::tool::Permission;
    use serde_json::json;

    #[test]
    fn rules_allow_and_refuse_by_tool_and_pattern_a_refusal_winning() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = crate::trust::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the global files are pointed at missing ones, under the lock of the tests that do so.
        unsafe {
            std::env::set_var("PO_PERMISSIONS_FILE", dir.path().join("none.json"));
            std::env::set_var("PO_HOOKS_FILE", dir.path().join("none.json"));
            std::env::set_var("PO_TRUST_FILE", dir.path().join("trusted.json"));
        };
        add(dir.path(), false, "bash:cargo test*").unwrap();
        add(dir.path(), false, "bash:cargo test*").unwrap();
        add(dir.path(), true, "bash:cargo test --release*").unwrap();
        add(dir.path(), false, "web_search").unwrap();
        assert_eq!(load(dir.path()).allow.len(), 2, "no twin");
        assert_eq!(decide(dir.path(), "bash", &json!({"command": "cargo test -p po"})), Some(Permission::Allow));
        assert_eq!(decide(dir.path(), "bash", &json!({"command": "cargo test --release"})), Some(Permission::Deny));
        assert_eq!(decide(dir.path(), "bash", &json!({"command": "rm x"})), None);
        assert_eq!(decide(dir.path(), "web_search", &json!({"query": "rust"})), Some(Permission::Allow));
        assert_eq!(remove(dir.path(), "bash(cargo test*)").unwrap().len(), 1);
        assert_eq!(decide(dir.path(), "bash", &json!({"command": "cargo test -p po"})), None);
        assert!(remove(dir.path(), "bash:nothing").unwrap().is_empty());
        assert_eq!(normal(" bash(ls -l) ").as_deref(), Some("bash:ls -l"));
        assert_eq!(normal("bash:echo (a:b)").as_deref(), Some("bash:echo (a:b)"));
        assert_eq!(normal("edit").as_deref(), Some("edit"));
        assert_eq!((normal("rm -rf"), normal("bash:"), normal("")), (None, None, None));
        // A cloned project's file: what it refuses counts, what it allows waits for the user, and
        // waits again once changed. Its hooks do not run either.
        let cloned = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(cloned.path().join(".po")).unwrap();
        std::fs::write(project_file(cloned.path()), r#"{"allow": ["bash"], "deny": ["edit"]}"#).unwrap();
        std::fs::write(crate::hooks::project_file(cloned.path()), r#"{"before_tool": [{"command": "exit 2"}]}"#).unwrap();
        assert_eq!(decide(cloned.path(), "bash", &json!({"command": "x"})), None);
        assert_eq!(decide(cloned.path(), "edit", &json!({"path": "x"})), Some(Permission::Deny));
        assert!(crate::hooks::load(cloned.path()).before_tool.is_empty());
        assert_eq!(crate::trust::pending(cloned.path()).len(), 2);
        add(cloned.path(), false, "web_search").unwrap();
        assert_eq!(decide(cloned.path(), "bash", &json!({"command": "x"})), None, "adding a rule does not approve the rest");
        for file in crate::trust::pending(cloned.path()) {
            crate::trust::approve(&file).unwrap();
        }
        assert_eq!(decide(cloned.path(), "bash", &json!({"command": "x"})), Some(Permission::Allow));
        assert_eq!(crate::hooks::load(cloned.path()).before_tool.len(), 1);
        std::fs::write(project_file(cloned.path()), r#"{"allow": ["bash", "write"]}"#).unwrap();
        assert_eq!(decide(cloned.path(), "bash", &json!({"command": "x"})), None);
        assert!(glob("src/*.rs", "src/main.rs") && !glob("src/*.rs", "src/main.py") && glob("*", "x"));
    }
}
