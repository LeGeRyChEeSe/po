//! Passwords and key passphrases of remote machines: in the Windows Credential Manager, never in
//! a file of Po nor on a command line. A secret not to remember is kept for the Windows session
//! only (until the user logs off): the session Po opens on that machine reads it there.

/// Keeps `secret` under `key`; `remember`: across restarts of the PC.
pub fn store(key: &str, user: &str, secret: &str, remember: bool) -> Result<(), String> {
    imp::store(key, user, secret, remember)
}

pub fn load(key: &str) -> Option<String> {
    imp::load(key)
}

pub fn forget(key: &str) {
    imp::forget(key);
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn store(key: &str, user: &str, secret: &str, remember: bool) -> Result<(), String> {
        let mut target = wide(key);
        let mut user = wide(user);
        let mut blob: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: if remember { CRED_PERSIST_LOCAL_MACHINE } else { CRED_PERSIST_SESSION },
            UserName: user.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        // SAFETY: every pointer is to a buffer alive for the call; Windows copies them.
        let ok = unsafe { CredWriteW(&credential, 0) };
        blob.fill(0);
        if ok != 0 { Ok(()) } else { Err(format!("Credential Manager: {}", std::io::Error::last_os_error())) }
    }

    pub fn load(key: &str) -> Option<String> {
        let target = wide(key);
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `found` receives a buffer Windows allocates, freed below with `CredFree`.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) };
        if ok == 0 || found.is_null() {
            return None;
        }
        // SAFETY: `found` is a valid CREDENTIALW whose blob holds `CredentialBlobSize` bytes.
        unsafe {
            let credential = &*found;
            let bytes = std::slice::from_raw_parts(credential.CredentialBlob, credential.CredentialBlobSize as usize);
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let text = String::from_utf16(&units).ok();
            CredFree(found as *const _);
            text
        }
    }

    pub fn forget(key: &str) {
        let target = wide(key);
        // SAFETY: a valid, NUL-ended wide string.
        unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
    }
}

#[cfg(not(windows))]
mod imp {
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Elsewhere than Windows, for this process only.
    static KEPT: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    pub fn store(key: &str, _user: &str, secret: &str, _remember: bool) -> Result<(), String> {
        KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.to_owned(), secret.to_owned());
        Ok(())
    }

    pub fn load(key: &str) -> Option<String> {
        KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(key).cloned()
    }

    pub fn forget(key: &str) {
        if let Some(kept) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            kept.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_secret_is_kept_read_back_and_forgotten() {
        let key = format!("po-test:{}", std::process::id());
        super::store(&key, "someone", "pässword", false).unwrap();
        assert_eq!(super::load(&key).as_deref(), Some("pässword"));
        super::forget(&key);
        assert_eq!(super::load(&key), None);
    }
}
