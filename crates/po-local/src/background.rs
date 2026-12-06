//! Information on a server left running in the background.

use std::path::PathBuf;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackgroundServerInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub port: u16,
    pub engine: String,
    pub model: String,
    pub endpoint: String,
    pub started_at: u64,
}

impl BackgroundServerInfo {
    pub fn file_path() -> Option<PathBuf> {
        crate::prefs::path().and_then(|p| p.parent().map(|d| d.join("background_server.json")))
    }

    pub fn load() -> Option<Self> {
        let path = Self::file_path()?;
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::file_path() else {
            return Err(std::io::Error::other("no config directory"));
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text)
    }

    pub fn forget() {
        if let Some(path) = Self::file_path() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// The models kept running beside the latest one (a model started "beside" the others): each
    /// still listed, stopped by `po unload` or by its own stop.
    fn others_path() -> Option<PathBuf> {
        crate::prefs::path().and_then(|p| p.parent().map(|d| d.join("background_others.json")))
    }

    pub fn others() -> Vec<Self> {
        Self::others_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save_others(list: &[Self]) {
        let Some(path) = Self::others_path() else { return };
        if list.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(list) {
            let _ = std::fs::write(path, text);
        }
    }

    /// Kept beside the next one: one record a port.
    pub fn keep_beside(self) {
        let mut list = Self::others();
        list.retain(|o| o.port != self.port);
        list.push(self);
        Self::save_others(&list);
    }

    /// The record of what served on `port` is forgotten (the latest's or one kept beside).
    pub fn forget_port(port: u16) {
        let mut list = Self::others();
        let before = list.len();
        list.retain(|o| o.port != port);
        if list.len() != before {
            Self::save_others(&list);
        }
        if Self::load().is_some_and(|b| b.port == port) {
            Self::forget();
        }
    }

    pub async fn is_alive(&self) -> bool {
        let client = match reqwest::Client::builder().timeout(std::time::Duration::from_millis(500)).build() {
            Ok(c) => c,
            Err(_) => return false,
        };
        client.get(format!("{}/models", self.endpoint)).send().await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::TEST_LOCK;

    #[test]
    fn background_server_info_serde() {
        let info = BackgroundServerInfo {
            pid: Some(12345),
            port: 18080,
            engine: "llama.cpp".to_string(),
            model: "qwen2.5".to_string(),
            endpoint: "http://127.0.0.1:18080/v1".to_string(),
            started_at: 1700000000,
        };
        let serialized = serde_json::to_string(&info).unwrap();
        let parsed: BackgroundServerInfo = serde_json::from_str(&serialized).unwrap();
        assert_eq!(info, parsed);
    }

    #[test]
    fn background_server_info_file_cycle() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let prefs_file = dir.path().join("local.json");
        unsafe { std::env::set_var("PO_LOCAL_PREFS", &prefs_file); }

        assert!(BackgroundServerInfo::load().is_none());

        let info = BackgroundServerInfo {
            pid: Some(42),
            port: 8080,
            engine: "strata".to_string(),
            model: "flash".to_string(),
            endpoint: "http://127.0.0.1:8080/v1".to_string(),
            started_at: 1700000001,
        };
        info.save().unwrap();

        let loaded = BackgroundServerInfo::load().expect("should load saved info");
        assert_eq!(loaded, info);

        BackgroundServerInfo::forget();
        assert!(BackgroundServerInfo::load().is_none());

        unsafe { std::env::remove_var("PO_LOCAL_PREFS"); }
    }

    #[test]
    fn models_kept_beside_are_listed_then_forgotten_by_port() {
        let _guard = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("PO_LOCAL_PREFS", dir.path().join("local.json")); }
        let at = |port: u16| BackgroundServerInfo {
            pid: None,
            port,
            engine: "llama.cpp".into(),
            model: format!("m{port}"),
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            started_at: 1,
        };
        at(18080).keep_beside();
        at(18081).keep_beside();
        at(18080).keep_beside();
        assert_eq!(BackgroundServerInfo::others().iter().map(|o| o.port).collect::<Vec<_>>(), vec![18081, 18080]);
        at(18082).save().unwrap();
        BackgroundServerInfo::forget_port(18081);
        BackgroundServerInfo::forget_port(18082);
        assert_eq!(BackgroundServerInfo::others().len(), 1);
        assert!(BackgroundServerInfo::load().is_none());
        BackgroundServerInfo::forget_port(18080);
        assert!(BackgroundServerInfo::others().is_empty());
        unsafe { std::env::remove_var("PO_LOCAL_PREFS"); }
    }
}
