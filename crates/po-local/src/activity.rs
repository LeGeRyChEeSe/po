//! What the local engines are doing now, as every Po on this PC sees it: a model being started
//! or stopped, by whichever process does it.
//!
//! A model is often started by another process than the session waiting for it: `po load` run
//! for a pack chosen on the phone, another session, the cockpit, a script. The session itself
//! then saw nothing until the model answered - the user pressed Resume and nothing seemed to
//! happen. So the process doing it writes what it does in a small file of its own (`activity/`,
//! next to Po's other local files), and every session reads the folder to show it.
//!
//! A file is written again every second while its work goes on, and removed when it ends: one
//! not written for [`STALE`] belongs to a process that died, and is ignored (and cleared).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A file not written for this long is a dead process's.
pub const STALE: Duration = Duration::from_secs(6);
/// How often a running activity writes its file again.
const BEAT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Start,
    Stop,
}

/// One model being started or stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub model: String,
    pub action: Action,
    /// Where it stands, in the user's language ("loading the weights…"); may be empty.
    #[serde(default)]
    pub stage: String,
    /// When it began, in milliseconds since the epoch.
    pub since_ms: u64,
    /// The process doing it.
    pub pid: u32,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The folder of the activities (`PO_ACTIVITY_DIR` for tests).
pub fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PO_ACTIVITY_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    crate::prefs::path().and_then(|p| p.parent().map(|d| d.join("activity")))
}

fn write(path: &std::path::Path, activity: &Activity) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(text) = serde_json::to_string(activity) else { return };
    // Whole or not at all: a reader never sees half a file.
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Said to every Po while it lives; ended (its file removed) when dropped.
pub struct Guard {
    path: Option<PathBuf>,
    state: Arc<Mutex<Activity>>,
    stop: Arc<AtomicBool>,
    beat: Option<std::thread::JoinHandle<()>>,
}

impl Guard {
    /// Where it stands now; written at once.
    pub fn stage(&self, stage: impl Into<String>) {
        let stage = stage.into();
        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.stage == stage {
                return;
            }
            state.stage = stage;
            state.clone()
        };
        if let Some(path) = &self.path {
            write(path, &snapshot);
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(beat) = self.beat.take() {
            beat.thread().unpark();
            let _ = beat.join();
        }
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Starts saying that this process starts or stops `model`.
pub fn begin(model: impl Into<String>, action: Action, stage: impl Into<String>) -> Guard {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Two begun in the same millisecond keep their order.
    static LAST: Mutex<u64> = Mutex::new(0);
    let since_ms = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        *last = now_ms().max(*last + 1);
        *last
    };
    let activity = Activity { model: model.into(), action, stage: stage.into(), since_ms, pid: std::process::id() };
    let path = dir().map(|d| d.join(format!("{}-{}.json", activity.pid, NEXT.fetch_add(1, Ordering::Relaxed))));
    let state = Arc::new(Mutex::new(activity));
    let stop = Arc::new(AtomicBool::new(false));
    let beat = path.clone().map(|path| {
        let (state, stop) = (state.clone(), stop.clone());
        write(&path, &state.lock().unwrap_or_else(|e| e.into_inner()));
        std::thread::spawn(move || {
            loop {
                std::thread::park_timeout(BEAT);
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let snapshot = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
                write(&path, &snapshot);
            }
        })
    });
    Guard { path, state, stop, beat }
}

/// What the engines are doing now on this PC, oldest first.
pub fn current() -> Vec<Activity> {
    let Some(dir) = dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let fresh = entry.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age < STALE);
        if !fresh {
            // Its process died without clearing it.
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if let Some(activity) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Activity>(&t).ok()) {
            out.push(activity);
        }
    }
    out.sort_by_key(|a| a.since_ms);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared by the tests that set `PO_ACTIVITY_DIR`.
    static ENV: Mutex<()> = Mutex::new(());

    #[test]
    fn an_activity_is_seen_while_it_lives_and_gone_after() {
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the tests touching PO_ACTIVITY_DIR hold ENV.
        unsafe { std::env::set_var("PO_ACTIVITY_DIR", dir.path()) };
        let loading = begin("qwen", Action::Start, "starting");
        let seen = current();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].model.as_str(), seen[0].action, seen[0].stage.as_str()), ("qwen", Action::Start, "starting"));
        loading.stage("loading the weights");
        assert_eq!(current()[0].stage, "loading the weights");
        let stopping = begin("gemma", Action::Stop, "");
        assert_eq!(current().iter().map(|a| a.model.as_str()).collect::<Vec<_>>(), ["qwen", "gemma"], "oldest first");
        drop(loading);
        drop(stopping);
        assert!(current().is_empty(), "ended: gone");
        // SAFETY: as above.
        unsafe { std::env::remove_var("PO_ACTIVITY_DIR") };
    }

    /// A file its process stopped writing (it died) is not shown, and is cleared.
    #[test]
    fn a_dead_processs_activity_is_ignored() {
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the tests touching PO_ACTIVITY_DIR hold ENV.
        unsafe { std::env::set_var("PO_ACTIVITY_DIR", dir.path()) };
        let path = dir.path().join("1-0.json");
        write(&path, &Activity { model: "old".into(), action: Action::Start, stage: String::new(), since_ms: 0, pid: 1 });
        let old = SystemTime::now() - STALE - Duration::from_secs(1);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        assert!(current().is_empty());
        assert!(!path.exists(), "cleared");
        // SAFETY: as above.
        unsafe { std::env::remove_var("PO_ACTIVITY_DIR") };
    }
}
