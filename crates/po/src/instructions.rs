//! Project instructions: `AGENTS.md`, `CLAUDE.md`, `PO.md`, and Po's own memory.
//!
//! `AGENTS.md` has become the common format of agent harnesses; `CLAUDE.md` is the one many
//! repositories already have. Reading them spares the user from repeating their guidelines,
//! and Po from inventing yet another format. Read once, at startup: the system prompt must stay
//! identical from one turn to the next so that the server reuses its cache.

use std::path::{Path, PathBuf};

const NAMES: &[&str] = &["AGENTS.md", "CLAUDE.md", "PO.md"];
/// Beyond this, the instructions would cost more context than they bring.
const MAX_TOTAL: usize = 40 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instructions {
    pub files: Vec<PathBuf>,
    pub text: String,
    pub truncated: bool,
}

/// Files kept, from the most general to the closest: the user, then the repository root,
/// then each folder down to the workspace. The closest speaks last, so it prevails in case of
/// contradiction.
pub fn discover(workspace: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(home) = dirs::home_dir() {
        // Po's own global instructions only: another tool's files (Claude Code's) are its, not Po's.
        let candidate = home.join(".po").join("AGENTS.md");
        if candidate.is_file() {
            files.push(candidate);
        }
    }
    // Walk up to the repository root (the folder containing `.git`) without going past it:
    // an AGENTS.md found above would belong to another project.
    let mut chain = Vec::new();
    let mut dir = Some(workspace);
    while let Some(current) = dir {
        chain.push(current.to_path_buf());
        if current.join(".git").exists() {
            break;
        }
        dir = current.parent();
    }
    if !chain.last().is_some_and(|d| d.join(".git").exists()) {
        // No repository: only the workspace counts.
        chain.truncate(1);
    }
    chain.reverse();
    for dir in chain {
        for name in NAMES {
            let candidate = dir.join(name);
            if candidate.is_file() && !files.contains(&candidate) {
                files.push(candidate);
            }
        }
    }
    files
}

/// Po's memory folders for this working folder (the global one, then the project's): read by
/// the model, written through its `memory` tool. Po keeps its own and reads no other tool's.
pub fn memory_dirs(workspace: &Path) -> Vec<PathBuf> {
    po_tools::memory::global_dir().into_iter().chain(po_tools::memory::project_dir(workspace)).collect()
}

pub fn load(workspace: &Path) -> Instructions {
    let files = discover(workspace);
    let mut text = String::new();
    let mut truncated = false;
    let mut kept = Vec::new();
    for file in files {
        let Ok(content) = std::fs::read_to_string(&file) else { continue };
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        let block = format!("\n\n## Instructions - {}\n{content}", file.display());
        if text.len() + block.len() > MAX_TOTAL {
            truncated = true;
            break;
        }
        text.push_str(&block);
        kept.push(file);
    }
    // Its own memory last: how to keep it, and what it holds.
    text.push_str(&po_tools::memory::prompt_block(workspace));
    Instructions { files: kept, text, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_speaks_last_and_discovery_stops_at_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let nested = repo.join("crates").join("x");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "outside the repository").unwrap();
        std::fs::write(repo.join("AGENTS.md"), "root").unwrap();
        std::fs::write(nested.join("CLAUDE.md"), "closest").unwrap();

        let files = discover(&nested);
        let local: Vec<_> = files.iter().filter(|f| f.starts_with(root.path())).collect();
        assert_eq!(local, vec![&repo.join("AGENTS.md"), &nested.join("CLAUDE.md")]);
        let text = load(&nested).text;
        assert!(text.find("root").unwrap() < text.find("closest").unwrap());
        assert!(!text.contains("outside the repository"));
    }

    /// Po reads its own instructions and memory only: another tool's (`.claude/`) are not its.
    #[test]
    fn another_tools_folder_is_not_read_and_po_memory_always_is() {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        std::fs::create_dir_all(ws.join(".claude")).unwrap();
        std::fs::write(ws.join(".claude").join("CLAUDE.md"), "claude code only").unwrap();
        std::fs::write(ws.join("AGENTS.md"), "the project's").unwrap();
        let text = load(&ws).text;
        assert!(text.contains("the project's"));
        assert!(!text.contains("claude code only"));
        assert!(text.contains("## Your memory"), "the memory block, even empty");
    }

    #[test]
    fn without_a_repository_only_the_workspace_counts() {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "parent").unwrap();
        std::fs::write(ws.join("AGENTS.md"), "here").unwrap();
        let local: Vec<_> = discover(&ws).into_iter().filter(|f| f.starts_with(root.path())).collect();
        assert_eq!(local, vec![ws.join("AGENTS.md")]);
    }
}
