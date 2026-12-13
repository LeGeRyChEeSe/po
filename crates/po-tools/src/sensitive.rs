//! Files that hold credentials: SSH keys, tokens, Po's own link to GitHub and to the phones.
//! Reading is open on the whole machine, but a page or a file that misleads the model must not
//! get one of these into the conversation: reading them asks the user.

/// Folders that hold credentials.
const FOLDERS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".po-release", ".password-store"];
/// Files that hold them, wherever they are.
const FILES: &[&str] =
    &[".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc", ".pgpass", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];
/// What is secret in Po's own data folder.
const PO: &[&str] = &["github.json", "link", "live", "keychain", "identities.json"];

/// Whether a path (as written, or absolute) names a credentials file or folder.
pub fn is_sensitive(path: &str) -> bool {
    let lower = path.to_lowercase();
    let parts: Vec<&str> = lower
        .split(['/', '\\'])
        .map(|p| p.trim_matches(|c: char| c == '"' || c == '\'' || c == '`' || c.is_whitespace()))
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    parts.iter().enumerate().any(|(i, part)| {
        let next = parts.get(i + 1);
        FOLDERS.contains(part)
            || FILES.contains(part)
            // `~/.s*/id_*`: a pattern over the hidden folders.
            || (part.starts_with('.') && part.len() > 1 && part.contains(['*', '?', '[']) && next.is_some())
            || (*part == "gh" && next.is_some_and(|f| f.starts_with("hosts")))
            || (*part == "po" && next.is_some_and(|f| PO.contains(f)))
    })
}

/// The home folder itself, as a place to search: its contents include the credentials.
pub fn is_home(path: &str) -> bool {
    let path = path.trim().trim_matches(['"', '\'']).trim_end_matches(['/', '\\']);
    matches!(path, "~" | "$HOME" | "${HOME}" | "$env:USERPROFILE" | "%USERPROFILE%")
        || dirs::home_dir()
            .is_some_and(|h| h.to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(&path.replace('\\', "/")))
}

/// Whether a command names one, in any of its words (`--file=~/.ssh/id_rsa` included).
pub fn in_command(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || matches!(c, '=' | ';' | '|' | '&' | '(' | ')' | '<' | '>' | ',' | '@'))
        .any(is_sensitive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_told_from_ordinary_files() {
        for path in [
            "~/.ssh/id_ed25519",
            r"C:\Users\me\.ssh\config",
            "/home/me/.aws/credentials",
            "../../.netrc",
            r"C:\Users\me\AppData\Roaming\po\github.json",
            "~/.config/po/link/identity.json",
            "~/.config/po/live/12.json",
            "~/.config/gh/hosts.yml",
            "~/.s*/id_x",
            "\"$HOME/.ssh/x\"",
        ] {
            assert!(is_sensitive(path), "{path}");
        }
        for path in [
            "src/main.rs",
            ".github/workflows/ci.yml",
            "crates/po/src/github.rs",
            "docs/ssh.md",
            ".gitignore",
            "~/.config/po/ui.json",
            ".*",
        ] {
            assert!(!is_sensitive(path), "{path}");
        }
        assert!(in_command("cd ~/.ssh && cat x") && in_command("base64 --input=/home/me/.ssh/id_rsa"));
        assert!(!in_command("ls -la src"));
        assert!(is_home("~/") && is_home("$HOME") && !is_home("~/project"));
    }
}
