//! What a project may decide by itself. A cloned repository can carry `.po/hooks.json` (commands
//! Po runs) and `.po/permissions.json` (commands allowed without asking): neither counts before
//! the user approved that very text. A file that changes since has to be approved again; what a
//! project *refuses* always counts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where the approved texts are kept: file → its text.
fn store() -> Option<PathBuf> {
    std::env::var_os("PO_TRUST_FILE")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".po").join("trusted.json")))
}

fn read() -> BTreeMap<String, String> {
    store().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn key(file: &Path) -> String {
    file.canonicalize().unwrap_or_else(|_| file.to_path_buf()).display().to_string()
}

/// Whether the user approved `text` as what `file` says.
pub fn approved(file: &Path, text: &str) -> bool {
    read().get(&key(file)).is_some_and(|t| t == text)
}

/// Approves `file` as it is now.
pub fn approve(file: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let path = store().ok_or("no home folder")?;
    let mut all = read();
    all.insert(key(file), text);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The project's files that wait for the user's approval. In the home folder, the project's file
/// is the global one: the user's own.
pub fn pending(workspace: &Path) -> Vec<PathBuf> {
    let waits = |file: &Path| !std::fs::read_to_string(file).is_ok_and(|t| approved(file, &t));
    let mut files = Vec::new();
    let hooks = crate::hooks::project_file(workspace);
    if crate::hooks::files(workspace).first() != Some(&hooks) && crate::hooks::declares(&hooks) && waits(&hooks) {
        files.push(hooks);
    }
    let rules = crate::rules::project_file(workspace);
    if crate::rules::files(workspace).first() != Some(&rules) && crate::rules::allows(&rules) && waits(&rules) {
        files.push(rules);
    }
    files
}

/// Held by the tests that point these files elsewhere.
#[cfg(test)]
pub(crate) static TEST_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
