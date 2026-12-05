//! Po's keychain: the private keys the user gives Po once (pasted, from the phone, or from a file
//! of the PC) and picks again for any connection. A key is kept encrypted for the user's Windows
//! account (DPAPI: only this account on this PC reads it back); its passphrase, when it has one,
//! in the Windows Credential Manager. Beside them, what can be shown: a name, the type, the
//! fingerprint and the public key - never the private key.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A key of the keychain, as it can be shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyInfo {
    pub id: String,
    pub label: String,
    /// `ED25519`, `RSA`, `ECDSA`…
    pub kind: String,
    /// `SHA256:…`.
    pub fingerprint: String,
    /// The public key, one line (`ssh-ed25519 AAAA… label`), to put in `authorized_keys`.
    pub public: String,
    /// It has a passphrase (kept by Po).
    pub encrypted: bool,
    /// Seconds since 1970.
    pub added: u64,
}

/// How an import ended, when it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The key is encrypted: its passphrase is needed.
    NeedPassphrase,
    /// The passphrase given does not open it.
    WrongPassphrase,
    /// Not a private key Po can read (a public key, a PuTTY file…), and why.
    NotAKey(String),
    Failed(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::NeedPassphrase => f.write_str("this key is encrypted: its passphrase is needed"),
            ImportError::WrongPassphrase => f.write_str("wrong passphrase"),
            ImportError::NotAKey(why) => write!(f, "not a private key Po can read: {why}"),
            ImportError::Failed(why) => f.write_str(why),
        }
    }
}

/// A reference to a key of the keychain in a connection (`Spec::key`).
pub const PREFIX: &str = "keychain:";

fn dir() -> Option<PathBuf> {
    std::env::var_os("PO_KEYCHAIN_DIR").map(PathBuf::from).or_else(|| dirs::config_dir().map(|d| d.join("po").join("keys")))
}

fn secret_name(id: &str) -> String {
    format!("po-key:{id}")
}

/// Every key, the latest added first.
pub fn list() -> Vec<KeyInfo> {
    let Some(dir) = dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut keys: Vec<KeyInfo> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str::<KeyInfo>(&std::fs::read_to_string(e.path()).ok()?).ok())
        // A key is its sealed file and what is shown of it; any other file is not one.
        .filter(|k| !k.id.is_empty() && dir.join(format!("{}.key", k.id)).is_file())
        .collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.added));
    keys
}

/// A private key in OpenSSH or PEM form; PuTTY's own (`.ppk`) is named as such.
fn read(text: &str, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey, ImportError> {
    let text = text.trim();
    if text.starts_with("PuTTY-User-Key-File") {
        return Err(ImportError::NotAKey("a PuTTY key (.ppk): export it from PuTTYgen as an OpenSSH key".into()));
    }
    if text.starts_with("ssh-") || text.starts_with("ecdsa-") {
        return Err(ImportError::NotAKey("a public key: the private one is needed".into()));
    }
    match russh::keys::decode_secret_key(text, None) {
        Ok(key) => Ok(key),
        Err(first) => {
            let encrypted = text.contains("ENCRYPTED") || matches!(first, russh::keys::Error::KeyIsEncrypted) || first.to_string().to_lowercase().contains("encrypted");
            match passphrase.filter(|p| !p.is_empty()) {
                Some(pass) => russh::keys::decode_secret_key(text, Some(pass)).map_err(|_| if encrypted { ImportError::WrongPassphrase } else { ImportError::NotAKey(first.to_string()) }),
                None if encrypted => Err(ImportError::NeedPassphrase),
                None => Err(ImportError::NotAKey(first.to_string())),
            }
        }
    }
}

/// Adds a key to the keychain (its text as the file holds it); the same key again is the one
/// already there.
pub fn import(label: &str, text: &str, passphrase: Option<&str>) -> Result<KeyInfo, ImportError> {
    let key = read(text, passphrase)?;
    let fingerprint = key.public_key().fingerprint(russh::keys::HashAlg::Sha256).to_string();
    if let Some(known) = list().into_iter().find(|k| k.fingerprint == fingerprint) {
        return Ok(known);
    }
    let encrypted = passphrase.is_some_and(|p| !p.is_empty()) && russh::keys::decode_secret_key(text.trim(), None).is_err();
    let id = fingerprint.trim_start_matches("SHA256:").chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>();
    let kind = key.algorithm().as_str().trim_start_matches("ssh-").to_uppercase();
    let label = if label.trim().is_empty() { format!("{kind} {}", &id[..6.min(id.len())]) } else { label.trim().to_owned() };
    let public = format!("{} {}", key.public_key().to_openssh().map_err(|e| ImportError::Failed(e.to_string()))?, label.replace(' ', "_"));
    let info = KeyInfo {
        id: id.clone(),
        label,
        kind,
        fingerprint,
        public,
        encrypted,
        added: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    };
    let dir = dir().ok_or_else(|| ImportError::Failed("no data folder".into()))?;
    std::fs::create_dir_all(&dir).map_err(|e| ImportError::Failed(e.to_string()))?;
    let sealed = protect::seal(text.trim().as_bytes()).map_err(ImportError::Failed)?;
    protect::write_private(&dir, &dir.join(format!("{id}.key")), &sealed).map_err(|e| ImportError::Failed(e.to_string()))?;
    if encrypted && let Some(pass) = passphrase {
        crate::secrets::store(&secret_name(&id), &info.label, pass, true).map_err(ImportError::Failed)?;
    }
    std::fs::write(dir.join(format!("{id}.json")), serde_json::to_string_pretty(&info).unwrap_or_default()).map_err(|e| ImportError::Failed(e.to_string()))?;
    Ok(info)
}

/// Adds the key a file of this PC holds.
pub fn import_file(path: &str, label: &str, passphrase: Option<&str>) -> Result<KeyInfo, ImportError> {
    let text = std::fs::read_to_string(path).map_err(|e| ImportError::Failed(format!("{path}: {e}")))?;
    let label = if label.trim().is_empty() { std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { label.to_owned() };
    import(&label, &text, passphrase)
}

/// The key itself, for a connection.
pub fn load(id: &str) -> Result<russh::keys::PrivateKey, String> {
    let dir = dir().ok_or("no data folder")?;
    let sealed = std::fs::read(dir.join(format!("{id}.key"))).map_err(|_| format!("no key {id} in Po's keychain"))?;
    let text = protect::open(&sealed)?;
    let text = String::from_utf8(text).map_err(|e| e.to_string())?;
    let passphrase = crate::secrets::load(&secret_name(id));
    read(&text, passphrase.as_deref()).map_err(|e| e.to_string())
}

/// Removes a key (its file, its passphrase).
pub fn remove(id: &str) -> Result<(), String> {
    let dir = dir().ok_or("no data folder")?;
    let meta = dir.join(format!("{id}.json"));
    if !meta.is_file() {
        return Err(format!("no key {id} in Po's keychain"));
    }
    let _ = std::fs::remove_file(dir.join(format!("{id}.key")));
    std::fs::remove_file(meta).map_err(|e| e.to_string())?;
    crate::secrets::forget(&secret_name(id));
    Ok(())
}

/// The keys a private key file of the PC may be: the default folder to look in.
pub fn default_folder() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh"))
}

/// A file that may be a private key (by its name; its content is read only when chosen).
pub fn looks_like_key(name: &str) -> bool {
    let lower = name.to_lowercase();
    let not = ["known_hosts", "config", "authorized_keys", "environment"];
    !lower.ends_with(".pub") && !not.iter().any(|n| lower == *n || lower.starts_with(&format!("{n}."))) && !lower.ends_with(".old") && !lower.ends_with(".bak")
        && (lower.starts_with("id_") || lower.ends_with(".pem") || lower.ends_with(".key") || lower.ends_with(".ppk") || !lower.contains('.'))
}

#[cfg(windows)]
mod protect {
    use windows_sys::Win32::Foundation::LocalFree;

    /// Encrypted for this account already (`seal`): written as is.
    pub fn write_private(_dir: &std::path::Path, file: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
        std::fs::write(file, data)
    }
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: Windows filled `out` with `cbData` bytes it allocated; freed once copied.
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            bytes
        }
    }

    /// Encrypted for this Windows account.
    pub fn seal(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points to `data`, alive for the call; `out` receives a buffer Windows allocates.
        let ok = unsafe { CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        if ok == 0 { Err(format!("DPAPI: {}", std::io::Error::last_os_error())) } else { Ok(take(out)) }
    }

    pub fn open(data: &[u8]) -> Result<Vec<u8>, String> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `seal`.
        let ok = unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        if ok == 0 { Err(format!("DPAPI: {} (a key kept by another Windows account cannot be read)", std::io::Error::last_os_error())) } else { Ok(take(out)) }
    }
}

#[cfg(not(windows))]
mod protect {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    /// Elsewhere, kept as `~/.ssh` keeps them: readable by this account only - the folder 0700,
    /// the file created 0600 (never readable by others, not even for an instant). A plain write
    /// made it 0644 under the usual umask: readable by every account of the machine (2026-12-05).
    pub fn write_private(dir: &std::path::Path, file: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let _ = std::fs::remove_file(file);
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?;
        out.write_all(data)?;
        out.sync_all()
    }

    pub fn seal(data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
    pub fn open(data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key made by ssh-keygen with a passphrase: refused without it, refused with a wrong one,
    /// kept with the right one; read back for a connection; removed.
    #[test]
    fn an_encrypted_key_is_kept_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests of this module only, run with this variable as their own.
        unsafe { std::env::set_var("PO_KEYCHAIN_DIR", dir.path()) };
        let file = dir.path().join("id_test");
        let made = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "s3cret", "-C", "t", "-f"]).arg(&file).status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let public = std::fs::read_to_string(file.with_extension("pub")).unwrap();
        assert_eq!(import("test", &text, None), Err(ImportError::NeedPassphrase));
        assert_eq!(import("test", &text, Some("nope")), Err(ImportError::WrongPassphrase));
        let info = import("test", &text, Some("s3cret")).unwrap();
        assert!(info.encrypted && info.kind == "ED25519" && info.public.starts_with("ssh-ed25519 "));
        let kept = dir.path().join(format!("{}.key", info.id));
        // Windows: encrypted for the account; elsewhere: readable by this account only.
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&std::fs::read(&kept).unwrap()).contains("OPENSSH"), "never in clear on disk");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600, "readable by this account only");
            assert_eq!(std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(public.starts_with(info.public.split(' ').take(2).collect::<Vec<_>>().join(" ").as_str()), "the same public key");
        assert!(load(&info.id).is_ok());
        assert_eq!(list().len(), 1);
        assert_eq!(import("again", &text, Some("s3cret")).unwrap().id, info.id, "the same key once");
        remove(&info.id).unwrap();
        assert!(list().is_empty() && load(&info.id).is_err());
        assert!(matches!(import("pub", "ssh-ed25519 AAAA x", None), Err(ImportError::NotAKey(_))));
        assert!(looks_like_key("id_ed25519") && !looks_like_key("id_ed25519.pub") && !looks_like_key("known_hosts") && !looks_like_key("notes.txt"));
    }
}
