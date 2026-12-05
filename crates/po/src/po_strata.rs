//! Who holds the Strata Po installed, and what it is doing, for every process of Po at once.
//!
//! The Strata Po installed serves on its own port (18090), shared by every session, the service,
//! `po load` and the optimizer - each a process of its own. Guessing from what the port serves led
//! one session to stop another's model, an exit to stop a model restarted by someone else, an
//! unloaded model taken for one loading (2026-12-05 review). So who started it, and whether it is
//! loading, ready or measuring for an optimization, is written down in one small file, read by all.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the Strata Po installed is doing, and for whom.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Serving {
    /// The model it serves or loads (empty while an optimization holds it).
    pub model: String,
    /// The process that started it and may stop it; 0: kept in the background (`po load`, "keep"
    /// at a session's exit), for `po unload` or the next start to stop.
    pub owner: u32,
    /// `loading`, `ready` or `optimizing`.
    pub state: String,
    pub since: u64,
}

pub const LOADING: &str = "loading";
pub const READY: &str = "ready";
pub const OPTIMIZING: &str = "optimizing";

/// In Po's own engines folder, never beside the data folder (which the user may put on another
/// disk, among their own folders).
fn path() -> PathBuf {
    po_local::install::root().join(po_local::install::STRATA).join("serving.json")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn me() -> u32 {
    std::process::id()
}

/// The record, when its owner still runs (a crashed process's loading or optimizing holds nothing).
pub fn read() -> Option<Serving> {
    let s: Serving = serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()?;
    let alive = s.owner == 0 || s.owner == me() || po_tools::jobs::process_alive(s.owner);
    (alive || s.state == READY).then_some(s)
}

fn write(s: &Serving) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(s) {
        let _ = std::fs::write(p, text);
    }
}

/// This process starts loading `model` (or measuring with it, `state` = [`OPTIMIZING`]).
pub fn begin(model: &str, state: &str) {
    write(&Serving { model: model.to_owned(), owner: me(), state: state.to_owned(), since: now() });
}

/// `model` is served, held by this process (`owner` none) or kept in the background (`Some(0)`).
pub fn ready(model: &str, owner: Option<u32>) {
    write(&Serving { model: model.to_owned(), owner: owner.unwrap_or_else(me), state: READY.to_owned(), since: now() });
}

/// Nothing is served any more.
pub fn clear() {
    let _ = std::fs::remove_file(path());
}

/// Cleared only if this process still holds it (a start that failed, an optimization ended).
pub fn clear_if_mine() {
    if read().is_some_and(|s| s.owner == me()) {
        clear();
    }
}

/// Whether this process started `model` and still holds it.
pub fn mine(model: &str) -> bool {
    read().is_some_and(|s| s.owner == me() && s.model == model && s.state == READY)
}

/// Handed to the background: no session holds it any more, `po unload` or the next start stops it.
pub fn keep_in_background(model: &str) {
    ready(model, Some(0));
}

/// Why another process's work forbids stopping or replacing it now.
#[derive(Debug, Clone, PartialEq)]
pub enum Busy {
    /// An optimization measures with it (between two tries its port is free, but it is not).
    Optimizing,
    /// Another process is loading this model.
    Loading(String),
}

pub fn busy() -> Option<Busy> {
    busy_for(&read()?, me())
}

/// What `s` forbids to the process `me`: nothing to its own owner.
fn busy_for(s: &Serving, me: u32) -> Option<Busy> {
    if s.owner == me {
        return None;
    }
    match s.state.as_str() {
        OPTIMIZING => Some(Busy::Optimizing),
        LOADING => Some(Busy::Loading(s.model.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serving(owner: u32, state: &str) -> Serving {
        Serving { model: "m".into(), owner, state: state.into(), since: 0 }
    }

    #[test]
    fn only_another_process_s_loading_or_optimizing_holds_the_strata_of_po() {
        // Another process measures (even between two tries) or loads: held.
        assert_eq!(busy_for(&serving(7, OPTIMIZING), 1), Some(Busy::Optimizing));
        assert_eq!(busy_for(&serving(7, LOADING), 1), Some(Busy::Loading("m".into())));
        // Its own work never holds the process doing it.
        assert_eq!(busy_for(&serving(1, OPTIMIZING), 1), None);
        // A model ready, even unloaded by `/model unload`, or kept in the background: free to
        // replace (whether it writes is asked of the server itself).
        assert_eq!(busy_for(&serving(7, READY), 1), None);
        assert_eq!(busy_for(&serving(0, READY), 1), None);
    }
}
