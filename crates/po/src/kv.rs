//! The disk parking of the session server's cache (see `po_local::kvstore`), plugged into the
//! agent, and the session switch of `/resume`.
//!
//! Finding where the server saves its files means reading its command line, which takes about a
//! second on Windows: it runs in the background. The server may not run yet when the session
//! opens (Po starts the model itself, or the user does later): the search is then made again,
//! at most every few seconds, until the server is found - before, a session opened before its
//! server never saved its cache at all.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use po_local::kvstore::{self, KvStore};

/// The parking of the session's server, once found.
static STORE: Mutex<Option<KvStore>> = Mutex::new(None);
/// The search for it, while it is not found.
static SEARCH: Mutex<Option<Search>> = Mutex::new(None);
/// Session to switch to when Po restarts (`/resume`).
static RESUME_TARGET: Mutex<Option<String>> = Mutex::new(None);

/// A search made again no sooner than this after the last one that found nothing.
const SEARCH_AGAIN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct Search {
    base: String,
    port: u16,
    register: PathBuf,
    /// When the last search ended (`None`: none ended yet).
    ended: Option<Instant>,
    running: bool,
}

/// Po's registers of parked conversations.
pub fn register_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("po").join("kv"))
}

fn pref_number(key: &str) -> u64 {
    po_i18n::prefs::get_str(key).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// Starts looking for where the local server at `base_url` saves its slots, and plugs the
/// parking into the agent.
pub fn setup(agent: &mut po_agent::Agent, endpoint: &str, base_url: &str) {
    let local = base_url.contains("127.0.0.1") || base_url.contains("localhost");
    let (Some(port), Some(registers)) = (port_of(base_url), register_dir()) else { return };
    if !local {
        return;
    }
    *SEARCH.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Search { base: base_url.to_owned(), port, register: registers.join(format!("register-{port}.json")), ended: None, running: false });
    search();
    agent.set_parking(endpoint, Arc::new(DiskParking));
}

/// Starts a search in the background, unless one runs, the parking is found, or the last one
/// ended a moment ago.
fn search() {
    if STORE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return;
    }
    let search = {
        let mut guard = SEARCH.lock().unwrap_or_else(|e| e.into_inner());
        let Some(search) = guard.as_mut() else { return };
        if search.running || search.ended.is_some_and(|at| at.elapsed() < SEARCH_AGAIN) {
            return;
        }
        search.running = true;
        search.clone()
    };
    std::thread::spawn(move || {
        let store = kvstore::detect_save_dir(search.port).map(|dir| {
            KvStore::new(&search.base, dir, search.register.clone())
                .with_limits(pref_number("kv_quota_gb"), pref_number("kv_max_days"))
        });
        if let Some(store) = store {
            store.sweep();
            *STORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(store);
        }
        if let Some(search) = SEARCH.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            search.running = false;
            search.ended = Some(Instant::now());
        }
    });
}

/// Plugs the parking already set up into another agent (the Po Labs session).
pub fn attach(agent: &mut po_agent::Agent, endpoint: &str) {
    agent.set_parking(endpoint, Arc::new(DiskParking));
}

fn port_of(base_url: &str) -> Option<u16> {
    let rest = base_url.split("://").nth(1)?;
    let host = rest.split('/').next()?;
    host.rsplit(':').next()?.parse().ok()
}

fn searching() -> bool {
    SEARCH.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.running)
}

/// The parking, searched for again if it is not found yet, waiting for the search a few seconds
/// at most.
async fn store() -> Option<KvStore> {
    search();
    for _ in 0..60 {
        if let Some(found) = STORE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Some(found);
        }
        if !searching() {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

/// The parking, if already known (for display); a search starts in the background if not.
pub fn current() -> Option<KvStore> {
    search();
    STORE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

struct DiskParking;

/// The parking of the server's slot: its only one, or on a server of several the one the server
/// picks (`auto`: the last request's to save, the one a lone request runs in to load back). A
/// server that cannot do that (llama.cpp, a Strata from before it) refuses, and nothing is parked.
async fn slot_store() -> Option<KvStore> {
    let store = store().await?;
    match crate::chat::server_slots_at(store.root()).await? {
        1 => Some(store),
        _ => Some(store.on_slot("auto")),
    }
}

#[async_trait]
impl po_agent::Parking for DiskParking {
    async fn park(&self, key: &str) -> bool {
        match slot_store().await {
            Some(store) => store.park(key).await.is_ok(),
            None => false,
        }
    }

    async fn unpark(&self, key: &str) -> bool {
        match slot_store().await {
            Some(store) => store.unpark(key).await.is_some(),
            None => false,
        }
    }

    fn forget(&self, key: &str) {
        match current() {
            Some(store) => store.forget(key),
            None => {
                if let Some(dir) = register_dir() {
                    kvstore::forget_everywhere(&dir, key);
                }
            }
        }
    }
}

/// Parks the conversation as Po leaves it, so that resuming it later reads nothing again.
pub async fn park_on_exit(agent: &po_agent::Agent) {
    if agent.session.estimated_prompt_tokens() < kvstore::MIN_TOKENS {
        return;
    }
    agent.slot_back().await;
    if let (Some(parking), Some(key)) = (agent.parking(), &agent.session_key) {
        parking.park(key).await;
    }
}

/// Loads a resumed conversation back into the server, if it was parked.
pub async fn unpark_on_resume(agent: &po_agent::Agent) -> bool {
    match (agent.parking(), &agent.session_key) {
        (Some(parking), Some(key)) => parking.unpark(key).await,
        _ => false,
    }
}

pub fn take_resume_target() -> Option<String> {
    RESUME_TARGET.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_port_is_read_from_the_base_url() {
        assert_eq!(super::port_of("http://127.0.0.1:8080/v1"), Some(8080));
        assert_eq!(super::port_of("http://localhost:18080"), Some(18080));
        assert_eq!(super::port_of("https://api.example.com/v1"), None);
    }
}
