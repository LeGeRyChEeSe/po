//! Identities, as Termius has them: a user name with a key of the keychain and/or a password,
//! kept under a name and picked for any connection ("me on the servers", "deploy"). Changing an
//! identity changes every connection that uses it. Its password goes to the Windows Credential
//! Manager; the file of Po holds only what can be shown.

use serde::{Deserialize, Serialize};

use crate::address::Spec;

/// An identity, as it can be shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub id: String,
    pub label: String,
    pub user: String,
    /// A key of the keychain (its id).
    pub key: Option<String>,
    /// A password is kept for it.
    pub password: bool,
}

fn file() -> Option<std::path::PathBuf> {
    std::env::var_os("PO_IDENTITIES").map(Into::into).or_else(|| dirs::config_dir().map(|d| d.join("po").join("identities.json")))
}

fn secret_name(id: &str) -> String {
    format!("po-identity:{id}")
}

pub fn list() -> Vec<Identity> {
    file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write(all: &[Identity]) -> Result<(), String> {
    let path = file().ok_or("no data folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, serde_json::to_string_pretty(all).unwrap_or_default()).map_err(|e| e.to_string())
}

pub fn get(id: &str) -> Option<Identity> {
    list().into_iter().find(|i| i.id == id)
}

/// Adds an identity (`id` empty) or changes one. `password`: `Some("")` forgets it, `None` keeps
/// what there is.
pub fn save(id: Option<&str>, label: &str, user: &str, key: Option<&str>, password: Option<&str>) -> Result<Identity, String> {
    let user = user.trim();
    if user.is_empty() {
        return Err("an identity needs a user name".into());
    }
    if let Some(key) = key.filter(|k| !k.is_empty())
        && !crate::keys::list().iter().any(|k| k.id == key)
    {
        return Err(format!("no key {key} in Po's keychain"));
    }
    let mut all = list();
    let id = match id.filter(|i| !i.is_empty()) {
        Some(id) => id.to_owned(),
        None => {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            format!("{:x}", stamp % 0xffff_ffff_ffff)
        }
    };
    let mut identity = all.iter().find(|i| i.id == id).cloned().unwrap_or_else(|| Identity { id: id.clone(), ..Identity::default() });
    identity.label = if label.trim().is_empty() { user.to_owned() } else { label.trim().to_owned() };
    identity.user = user.to_owned();
    identity.key = key.filter(|k| !k.is_empty()).map(str::to_owned);
    match password {
        Some("") => {
            crate::secrets::forget(&secret_name(&id));
            identity.password = false;
        }
        Some(password) => {
            crate::secrets::store(&secret_name(&id), user, password, true)?;
            identity.password = true;
        }
        None => {}
    }
    if identity.key.is_none() && !identity.password {
        return Err("an identity needs a key or a password".into());
    }
    all.retain(|i| i.id != id);
    all.push(identity.clone());
    all.sort_by_key(|i| i.label.to_lowercase());
    write(&all)?;
    Ok(identity)
}

pub fn remove(id: &str) -> Result<(), String> {
    let mut all = list();
    let before = all.len();
    all.retain(|i| i.id != id);
    if all.len() == before {
        return Err(format!("no identity {id}"));
    }
    crate::secrets::forget(&secret_name(id));
    write(&all)
}

/// The spec with what its identity gives: the user, the key (when the spec names none).
pub fn apply(spec: &mut Spec) {
    let Some(identity) = spec.identity.as_deref().and_then(get) else { return };
    spec.user = Some(identity.user.clone());
    if spec.key.is_none() {
        spec.key = identity.key.map(|k| format!("{}{k}", crate::keys::PREFIX));
    }
}

/// The password of a connection: kept for it, else its identity's.
pub fn password_for(spec: &Spec) -> Option<String> {
    crate::secrets::load(&spec.secret_key()).or_else(|| spec.identity.as_deref().and_then(|id| crate::secrets::load(&secret_name(id))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An identity with a password: kept, applied to a connection, its password found; changed
    /// without retyping its password; removed with its password.
    #[test]
    fn an_identity_fills_a_connection() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: this test alone sets it.
        unsafe { std::env::set_var("PO_IDENTITIES", dir.path().join("identities.json")) };
        assert!(save(None, "x", "", None, Some("p")).is_err(), "a user is needed");
        assert!(save(None, "x", "u", None, None).is_err(), "a key or a password is needed");
        let me = save(None, "Serveurs", "deploy", None, Some("pw-test-po")).unwrap();
        let mut spec = crate::address::parse("ftp://example.net/www").unwrap();
        spec.identity = Some(me.id.clone());
        apply(&mut spec);
        assert_eq!(spec.user.as_deref(), Some("deploy"));
        assert_eq!(password_for(&spec).as_deref(), Some("pw-test-po"));
        let renamed = save(Some(&me.id), "Prod", "deploy", None, None).unwrap();
        assert!(renamed.password && renamed.label == "Prod");
        assert_eq!(list().len(), 1);
        remove(&me.id).unwrap();
        assert!(list().is_empty() && password_for(&spec).is_none());
    }
}
