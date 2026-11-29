//! A pause of the local engine asked by a script: `po hold "<reason>"` stops Strata so that
//! another program has the card and the memory (a video generation), and `po release` starts it
//! again. Meanwhile the sessions know the engine is away on purpose and come back by
//! themselves: a turn waits for it instead of failing, and nothing starts it behind the
//! script's back.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A pause nobody lifted (the script died) stops being one after this long: the sessions then
/// report the engine missing as usual instead of waiting for ever.
pub const DEFAULT_MAX_SECS: u64 = 3 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hold {
    /// Why, in the script's words: shown to the user and told to the model.
    pub reason: String,
    /// When it began, in seconds since the epoch.
    pub since: u64,
    /// The port of the engine paused.
    pub port: u16,
    /// The model that ran, which `po release` starts again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default = "default_max")]
    pub max_secs: u64,
    /// The user wants the hand back: the script that holds the engine stops its work, gives the
    /// memory back and runs `po release` (`po hold-state` says `take-back`).
    #[serde(default)]
    pub take_back: bool,
}

fn default_max() -> u64 {
    DEFAULT_MAX_SECS
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Hold {
    pub fn new(reason: impl Into<String>, port: u16, model: Option<String>) -> Self {
        Self { reason: reason.into(), since: now(), port, model, max_secs: DEFAULT_MAX_SECS, take_back: false }
    }

    /// Past its time: forgotten as if lifted.
    pub fn expired(&self) -> bool {
        now().saturating_sub(self.since) > self.max_secs
    }

    /// Seconds since it began.
    pub fn elapsed_secs(&self) -> u64 {
        now().saturating_sub(self.since)
    }

    /// Whether it is about the engine behind `endpoint` (`http://127.0.0.1:8080/v1`).
    pub fn covers(&self, endpoint: &str) -> bool {
        let rest = endpoint.split_once("://").map_or(endpoint, |(_, rest)| rest);
        let authority = rest.split('/').next().unwrap_or(rest);
        let local = authority.starts_with("127.0.0.1:") || authority.starts_with("localhost:") || authority.starts_with("[::1]:");
        local && authority.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) == Some(self.port)
    }
}

/// `hold.json`, next to Po's other local files.
pub fn file_path() -> Option<PathBuf> {
    crate::prefs::path().and_then(|p| p.parent().map(|d| d.join("hold.json")))
}

/// The pause in force, if there is one and it has not run out.
pub fn active() -> Option<Hold> {
    let text = std::fs::read_to_string(file_path()?).ok()?;
    serde_json::from_str::<Hold>(&text).ok().filter(|h| !h.expired())
}

/// The pause in force for the engine behind `endpoint`.
pub fn active_for(endpoint: &str) -> Option<Hold> {
    active().filter(|h| h.covers(endpoint))
}

pub fn set(hold: &Hold) -> std::io::Result<()> {
    let path = file_path().ok_or_else(|| std::io::Error::other("no config directory"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(hold)?)
}

/// The user asks for the hand back: written in the pause, for the script to see. False when
/// there is no pause in force.
pub fn request_take_back() -> bool {
    let Some(mut hold) = active() else { return false };
    hold.take_back = true;
    set(&hold).is_ok()
}

/// Lifts the pause, whatever it was. Returns the one that was in force.
pub fn clear() -> Option<Hold> {
    let path = file_path()?;
    let held = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Hold>(&t).ok());
    let _ = std::fs::remove_file(path);
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_covers_its_own_port_on_this_machine_only() {
        let hold = Hold::new("video", 8080, None);
        assert!(hold.covers("http://127.0.0.1:8080/v1"));
        assert!(hold.covers("http://localhost:8080"));
        assert!(!hold.covers("http://127.0.0.1:18080/v1"), "another port");
        assert!(!hold.covers("https://api.example.com:8080/v1"), "not this machine");
    }

    #[test]
    fn a_pause_nobody_lifted_runs_out() {
        let mut hold = Hold::new("video", 8080, Some("qwen".into()));
        assert!(!hold.expired());
        hold.since -= DEFAULT_MAX_SECS + 1;
        assert!(hold.expired());
        let back: Hold = serde_json::from_str(r#"{"reason":"r","since":1,"port":8080}"#).unwrap();
        assert_eq!(back.max_secs, DEFAULT_MAX_SECS, "an older file without its limit gets the default");
    }

    #[test]
    fn a_pause_is_set_found_and_lifted() {
        let _guard = crate::prefs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("PO_LOCAL_PREFS", dir.path().join("local.json")) };
        assert!(active().is_none());
        set(&Hold::new("ComfyUI video", 8080, Some("qwen".into()))).unwrap();
        assert_eq!(active_for("http://127.0.0.1:8080/v1").map(|h| h.reason), Some("ComfyUI video".into()));
        assert!(!active().unwrap().take_back);
        assert!(request_take_back());
        assert!(active().unwrap().take_back, "the script sees the user wants the hand back");
        assert!(active_for("http://127.0.0.1:9090/v1").is_none());
        assert_eq!(clear().and_then(|h| h.model), Some("qwen".into()));
        assert!(active().is_none());
        unsafe { std::env::remove_var("PO_LOCAL_PREFS") };
    }
}
