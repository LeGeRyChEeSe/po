//! Po's own memory: what it learned and must not forget, kept by itself across sessions.
//!
//! Two places: a global one (`~/.po/memory`), for the user and how they want Po to work, and one
//! per project (`~/.po/memory/projects/<folder>`), for the project's decisions, pitfalls and
//! references. One memory per file, with its name, a one-line description and its type; an index
//! (`MEMORY.md`) per place, one line per memory, read into the system prompt of every session.
//! The `memory` tool writes them: the model needs no permission and no file format to get right,
//! which a small model would get wrong.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The four kinds of memory, as the model is told to pick them.
pub const KINDS: &[&str] = &["user", "feedback", "project", "reference"];

/// Beyond this, the index would cost more context than it brings: the oldest lines are cut.
const MAX_INDEX: usize = 12 * 1024;

/// `~/.po/memory`, or `PO_MEMORY_DIR` for tests and trials.
pub fn global_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PO_MEMORY_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    dirs::home_dir().map(|home| home.join(".po").join("memory"))
}

/// The folder of a project's memory: its path made into a name (`D:\Projets\Po` →
/// `D--Projets-Po`).
pub fn project_dir(workspace: &Path) -> Option<PathBuf> {
    let slug: String = workspace.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    global_dir().map(|dir| dir.join("projects").join(slug))
}

fn dir_of(scope: &str, workspace: &Path) -> Result<PathBuf, String> {
    match scope {
        "global" => global_dir().ok_or_else(|| "no home folder for the memory".to_owned()),
        "project" => project_dir(workspace).ok_or_else(|| "no home folder for the memory".to_owned()),
        other => Err(format!("unknown scope \"{other}\": project or global")),
    }
}

/// A name safe as a file name: lowercase, letters, digits and dashes.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(60).collect()
}

/// One memory as stored: its name, description and kind, then its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub name: String,
    pub description: String,
    pub kind: String,
    pub body: String,
}

impl Memory {
    fn render(&self) -> String {
        format!(
            "---\nname: {}\ndescription: {}\ntype: {}\n---\n\n{}\n",
            self.name,
            self.description.replace('\n', " "),
            self.kind,
            self.body.trim()
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("---")?;
        let (head, body) = rest.split_once("\n---")?;
        let field = |key: &str| {
            head.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}:")).map(|v| v.trim().to_owned())).unwrap_or_default()
        };
        Some(Self { name: field("name"), description: field("description"), kind: field("type"), body: body.trim().to_owned() })
    }
}

/// Every memory of a place, by name.
pub fn list(dir: &Path) -> Vec<Memory> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Memory> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && p.file_name().is_some_and(|n| n != "MEMORY.md"))
        .filter_map(|p| Memory::parse(&std::fs::read_to_string(&p).ok()?))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Writes the index of a place again from its memories.
fn reindex(dir: &Path) -> std::io::Result<()> {
    let lines: Vec<String> = list(dir).iter().map(|m| format!("- [{}]({}.md) ({}) - {}", m.name, m.name, m.kind, m.description)).collect();
    std::fs::write(dir.join("MEMORY.md"), lines.join("\n") + "\n")
}

/// Saves a memory (a new one, or the same name again to update it). Returns its file.
pub fn save(dir: &Path, memory: &Memory) -> Result<PathBuf, String> {
    let name = slug(&memory.name);
    if name.is_empty() {
        return Err("give the memory a short name (letters, digits, dashes)".to_owned());
    }
    if !KINDS.contains(&memory.kind.as_str()) {
        return Err(format!("unknown type \"{}\": user, feedback, project or reference", memory.kind));
    }
    if memory.description.trim().is_empty() || memory.body.trim().is_empty() {
        return Err("a memory needs a one-line description and its text".to_owned());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.md"));
    let stored = Memory { name, ..memory.clone() };
    std::fs::write(&path, stored.render()).map_err(|e| e.to_string())?;
    reindex(dir).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Forgets a memory (wrong, or no longer true).
pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(format!("{}.md", slug(name)));
    std::fs::remove_file(&path).map_err(|_| format!("no memory named \"{name}\""))?;
    reindex(dir).map_err(|e| e.to_string())
}

fn index_of(dir: &Path) -> String {
    let text = std::fs::read_to_string(dir.join("MEMORY.md")).unwrap_or_default();
    let text = text.trim();
    if text.len() <= MAX_INDEX {
        return text.to_owned();
    }
    let mut cut = text.len() - MAX_INDEX;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text[cut..].to_owned()
}

/// The block of the system prompt: how to use the memory, then the two indexes. Present even
/// when both are empty, so that the model knows it can remember.
pub fn prompt_block(workspace: &Path) -> String {
    let global = global_dir().map(|d| index_of(&d)).unwrap_or_default();
    let project = project_dir(workspace).map(|d| index_of(&d)).unwrap_or_default();
    let or_none = |s: &str| if s.is_empty() { "(nothing yet)".to_owned() } else { s.to_owned() };
    format!(
        "\n\n## Your memory\n\
         You keep a memory of your own across sessions, with the `memory` tool: one memory per fact, in the \
         project's memory or the global one (the user, how they want you to work - true for every project). \
         Save, by yourself and without being asked, what a later session must not have to learn again:\n\
         - `user`: who the user is, their role, what they know, their preferences;\n\
         - `feedback`: how the user wants you to work - a correction (\"never do X\"), or an approach they \
         confirmed - with the reason and how to apply it;\n\
         - `project`: a decision, a constraint, a pitfall found, the state of an ongoing work, with absolute \
         dates (not \"yesterday\");\n\
         - `reference`: where things are - a tool, a log, a service, a page.\n\
         Save it as soon as you learn it, in the same turn. Before saving, look at the index below: update a \
         memory that covers it (same name) rather than adding a twin, and delete one that turned out wrong. Do \
         not save what the code, the files or git already say, nor what only matters to this conversation. \
         The lines below are only an index: read a memory (`memory` with `read`) when its topic comes up. A \
         memory says what was true when written: check a file or a command it names before relying on it.\n\n\
         ### Global memory\n{}\n\n### This project's memory\n{}",
        or_none(&global),
        or_none(&project)
    )
}

/// The `memory` tool: Po's own memory, written without asking - it touches nothing of the user's.
pub struct MemoryTool;

#[async_trait::async_trait]
impl crate::Tool for MemoryTool {
    fn name(&self) -> &str {
        "memory"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "memory",
            "Your memory across sessions (see \"Your memory\"): `save` a memory (the same name again updates it), \
             `read` one, `delete` one that is wrong or no longer true, `list` them. `scope`: `project` (this \
             project) or `global` (the user, how they want you to work).",
            json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["save", "read", "delete", "list"]},
                    "scope": {"type": "string", "enum": ["project", "global"]},
                    "name": {"type": "string", "description": "short, with dashes: never-start-comfyui-by-hand"},
                    "type": {"type": "string", "enum": KINDS},
                    "description": {"type": "string", "description": "one line: what the index shows"},
                    "content": {"type": "string", "description": "the memory; for feedback and project, then a `Why:` line and a `How to apply:` line"}
                },
                "required": ["action"]
            }),
        )
    }

    fn permission(&self, _input: &Value) -> po_core::tool::Permission {
        // Po's own notes, out of the user's files.
        po_core::tool::Permission::Allow
    }

    async fn run(&self, id: &str, input: Value, ctx: &crate::ToolContext) -> po_core::ToolOutcome {
        let get = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let action = get("action");
        let scope = input.get("scope").and_then(Value::as_str).unwrap_or("project");
        let dir = match dir_of(scope, ctx.workspace.root()) {
            Ok(dir) => dir,
            Err(err) => return po_core::ToolOutcome::error(id, err),
        };
        match action.as_str() {
            "save" => {
                let memory = Memory { name: get("name"), description: get("description"), kind: get("type"), body: get("content") };
                match save(&dir, &memory) {
                    Ok(path) => po_core::ToolOutcome::ok(id, format!("saved ({scope}): {}", path.display()))
                        .with_display(format!("{} {} - {}", scope, slug(&memory.name), memory.description)),
                    Err(err) => po_core::ToolOutcome::error(id, err),
                }
            }
            "read" => match std::fs::read_to_string(dir.join(format!("{}.md", slug(&get("name"))))) {
                Ok(text) => po_core::ToolOutcome::ok(id, text),
                Err(_) => po_core::ToolOutcome::error(id, format!("no {scope} memory named \"{}\"", get("name"))),
            },
            "delete" => match delete(&dir, &get("name")) {
                Ok(()) => po_core::ToolOutcome::ok(id, format!("forgotten ({scope}): {}", get("name"))),
                Err(err) => po_core::ToolOutcome::error(id, err),
            },
            "list" | "" => {
                let lines: Vec<String> = list(&dir).iter().map(|m| format!("{} ({}) - {}", m.name, m.kind, m.description)).collect();
                po_core::ToolOutcome::ok(id, if lines.is_empty() { format!("no {scope} memory") } else { lines.join("\n") })
            }
            other => po_core::ToolOutcome::error(id, format!("unknown action \"{other}\": save, read, delete or list")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;

    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_memory_is_saved_updated_read_listed_and_forgotten_with_its_index() {
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let home = tempfile::tempdir().unwrap();
        // SAFETY: serialised by ENV.
        unsafe { std::env::set_var("PO_MEMORY_DIR", home.path()) };
        let project = tempfile::tempdir().unwrap();
        let ctx = crate::ToolContext::new(crate::Workspace::new(project.path()));
        let save = |name: &str, desc: &str| {
            json!({"action": "save", "scope": "project", "name": name, "type": "feedback", "description": desc,
                   "content": "Never start ComfyUI by hand.\nWhy: it shares the card with Strata.\nHow to apply: go through comfy_app."})
        };
        let saved = MemoryTool.run("m", save("Never start ComfyUI by hand", "ComfyUI only through comfy_app"), &ctx).await;
        assert!(!saved.is_error, "{}", saved.content);
        let dir = project_dir(ctx.workspace.root()).unwrap();
        assert!(dir.join("never-start-comfyui-by-hand.md").is_file());
        // The same name again updates it, no twin.
        MemoryTool.run("m", save("never-start-comfyui-by-hand", "ComfyUI only through comfy_app or the watchdog"), &ctx).await;
        assert_eq!(list(&dir).len(), 1);
        let block = prompt_block(ctx.workspace.root());
        assert!(block.contains("ComfyUI only through comfy_app or the watchdog"), "{block}");
        assert!(block.contains("### Global memory\n(nothing yet)"));
        let read = MemoryTool.run("m", json!({"action": "read", "name": "never-start-comfyui-by-hand"}), &ctx).await;
        assert!(read.content.contains("How to apply"));
        let wrong = MemoryTool.run("m", json!({"action": "save", "name": "x", "type": "mood", "description": "d", "content": "c"}), &ctx).await;
        assert!(wrong.is_error);
        MemoryTool.run("m", json!({"action": "delete", "name": "never-start-comfyui-by-hand"}), &ctx).await;
        assert!(list(&dir).is_empty());
        assert!(prompt_block(ctx.workspace.root()).contains("### This project's memory\n(nothing yet)"));
        unsafe { std::env::remove_var("PO_MEMORY_DIR") };
    }

    #[test]
    fn a_memory_file_reads_back_as_written() {
        let m = Memory { name: "a".into(), description: "d".into(), kind: "user".into(), body: "text\nmore".into() };
        assert_eq!(Memory::parse(&m.render()), Some(m));
    }
}
