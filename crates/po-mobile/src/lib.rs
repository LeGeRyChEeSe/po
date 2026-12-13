//! `po-mobile` - the phone's core, shared by the Android app (Kotlin) and, later, the iOS one
//! (Swift), through UniFFI.
//!
//! The interface only draws: signing in, the account's PCs, the link to each (kept up, made
//! again after a cut), the sessions followed (their conversation rebuilt from the events, with
//! the events missed during a cut replayed), and what the user does - all of it is here, so that
//! both apps behave the same and the tests reach it from Rust.
//!
//! Calls block (the app makes them off its main thread); what happens on its own (a session
//! changed, the link went, a turn ended) comes back through [`Listener`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use po_link::directory::Kind;
use po_link::github::{self, GitHub};
use po_link::phone::{Phone, Route};
use po_link::{Identity, Link};
use po_wire::{Conversation, Event, Feed, Reply, Request, Subscribe};

uniffi::setup_scaffolding!();

pub mod records;
pub use records::*;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("{reason}")]
    Network { reason: String },
    #[error("not signed in")]
    SignedOut,
    #[error("sign-in declined")]
    Denied,
    #[error("sign-in code expired")]
    Expired,
    #[error("{reason}")]
    Unreachable { reason: String },
    #[error("{reason}")]
    Refused { reason: String },
    #[error("{reason}")]
    Pc { reason: String },
}

fn network(e: impl std::fmt::Display) -> CoreError {
    CoreError::Network { reason: e.to_string() }
}

/// Where the phone keeps its secrets: its private key, its GitHub token, what it learned of the
/// directory (whose keys open the PCs' addresses). The app implements it with the platform's
/// protection - on Android, AES-GCM under a non-exportable key of the Android Keystore; on iOS,
/// the Keychain - so that nothing secret lies in a plain file. The core stays platform-neutral.
#[uniffi::export(with_foreign)]
pub trait SecretStore: Send + Sync {
    /// The secret `name`, if kept.
    fn load(&self, name: String) -> Option<Vec<u8>>;
    /// Keeps `value` as `name`; false if it could not be kept.
    fn save(&self, name: String, value: Vec<u8>) -> bool;
    fn remove(&self, name: String);
}

/// The names of the secrets.
const IDENTITY: &str = "identity";
const GITHUB: &str = "github";
const DIRECTORY: &str = "directory";

/// The directory's state, kept through the app's secret storage.
struct DirectoryState(Arc<dyn SecretStore>);

impl po_link::StateStore for DirectoryState {
    fn load(&self) -> Option<Vec<u8>> {
        self.0.load(DIRECTORY.into())
    }

    fn save(&self, bytes: &[u8]) {
        self.0.save(DIRECTORY.into(), bytes.to_vec());
    }
}

/// Moves the secrets an earlier version kept in plain files into the secret storage, then
/// deletes the files (only once kept: a failure leaves them for the next launch).
fn migrate(dir: &std::path::Path, secrets: &dyn SecretStore) {
    for (file, name) in [("identity.json", IDENTITY), ("github.json", GITHUB), ("directory.json", DIRECTORY)] {
        let path = dir.join(file);
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let kept = secrets.load(name.into()).is_some() || secrets.save(name.into(), bytes);
        if kept {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// What the app hears without asking.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// A followed session changed: the rows from `from` on, and the rest of its state.
    fn on_session(&self, pc: String, key: String, update: SessionUpdate);
    /// The link to a PC came up, went, or is being made again.
    fn on_link(&self, pc: String, state: LinkState);
    /// Worth a notification when the app is in the background: an approval or a question
    /// waits, a turn ended.
    fn on_alert(&self, pc: String, key: String, alert: Alert);
}

/// A session followed: its conversation, and the place in its events.
struct Followed {
    stop: tokio::sync::watch::Sender<bool>,
}

struct Inner {
    secrets: Arc<dyn SecretStore>,
    config: github::Config,
    phone: Phone,
    listener: Mutex<Option<Arc<dyn Listener>>>,
    login: Mutex<Option<String>>,
    pending: Mutex<Option<github::DeviceCode>>,
    links: Mutex<HashMap<String, Arc<Link>>>,
    /// One connection attempt at a time per PC.
    connecting: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    followed: Mutex<HashMap<(String, String), Followed>>,
    next_input: AtomicU64,
    /// The last answers of slow pages (engines, Studio), by PC: shown at once next time, while
    /// the PC is asked again (its survey takes seconds: versions, GitHub, model folders).
    cache: PathBuf,
}

#[derive(uniffi::Object)]
pub struct PoCore {
    runtime: tokio::runtime::Runtime,
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PoCore {
    /// A slow page's answer, kept for next time (see `Inner::cache`). A failure only costs the
    /// wait next time.
    fn keep(&self, pc: &str, page: &str, value: &impl serde::Serialize) {
        let Ok(text) = serde_json::to_vec(value) else { return };
        let _ = std::fs::create_dir_all(&self.inner.cache);
        let path = self.inner.cache.join(cache_name(pc, page));
        let fresh = path.with_extension("tmp");
        if std::fs::write(&fresh, text).is_ok() {
            let _ = std::fs::rename(&fresh, &path);
        }
    }

    fn kept<T: serde::de::DeserializeOwned>(&self, pc: &str, page: &str) -> Option<T> {
        serde_json::from_slice(&std::fs::read(self.inner.cache.join(cache_name(pc, page))).ok()?).ok()
    }
}

/// A cache file's name: the PC's id made harmless, then the page.
fn cache_name(pc: &str, page: &str) -> String {
    let safe: String = pc.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("{safe}-{page}.json")
}

impl Inner {
    fn listener(&self) -> Option<Arc<dyn Listener>> {
        lock(&self.listener).clone()
    }

    fn stored_token(&self) -> Option<String> {
        let v: serde_json::Value = serde_json::from_slice(&self.secrets.load(GITHUB.into())?).ok()?;
        (v["api"].as_str() == Some(self.config.api.as_str())).then(|| v["token"].as_str().map(str::to_owned)).flatten()
    }

    async fn attach(&self, token: String) -> Result<String, CoreError> {
        let login = self.phone.attach(GitHub::new(&self.config, token), Some(Arc::new(DirectoryState(self.secrets.clone())))).await.map_err(|e| match e {
            github::Error::Status(401, _) => CoreError::SignedOut,
            other => network(other),
        })?;
        *lock(&self.login) = Some(login.clone());
        Ok(login)
    }

    /// The link to `pc`, made if needed.
    async fn link(self: &Arc<Self>, pc: &str) -> Result<Arc<Link>, CoreError> {
        if let Some(link) = lock(&self.links).get(pc).filter(|l| !l.is_closed()).cloned() {
            return Ok(link);
        }
        let gate = lock(&self.connecting).entry(pc.to_owned()).or_default().clone();
        let _held = gate.lock().await;
        if let Some(link) = lock(&self.links).get(pc).filter(|l| !l.is_closed()).cloned() {
            return Ok(link);
        }
        if let Some(l) = self.listener() {
            l.on_link(pc.to_owned(), LinkState::Connecting);
        }
        let result = self.phone.connect(pc).await;
        let (link, route) = match result {
            Ok(found) => found,
            Err(e) => {
                if let Some(l) = self.listener() {
                    l.on_link(pc.to_owned(), LinkState::Down { reason: e.to_string() });
                }
                return Err(match e {
                    po_link::phone::ConnectError::Refused(m) => CoreError::Refused { reason: m },
                    other => CoreError::Unreachable { reason: other.to_string() },
                });
            }
        };
        let link = Arc::new(link);
        lock(&self.links).insert(pc.to_owned(), link.clone());
        let (address, punched) = match route {
            Route::Direct(a) => (a.to_string(), false),
            Route::Punched(a) => (a.to_string(), true),
        };
        if let Some(l) = self.listener() {
            l.on_link(pc.to_owned(), LinkState::Up { address, punched, name: link.name.clone() });
        }
        // Said when it goes, so that the app shows it and the sessions reconnect.
        let (watch, me, id) = (link.clone(), self.clone(), pc.to_owned());
        tokio::spawn(async move {
            watch.closed().await;
            let current = lock(&me.links).get(&id).is_some_and(|l| Arc::ptr_eq(l, &watch));
            if current {
                lock(&me.links).remove(&id);
                if let Some(l) = me.listener() {
                    l.on_link(id, LinkState::Down { reason: "connection lost".into() });
                }
            }
        });
        Ok(link)
    }

    async fn request(self: &Arc<Self>, pc: &str, request: Request, wait: Duration) -> Result<Reply, CoreError> {
        // One retry on a fresh link: the first may have died in a tunnel unnoticed.
        for attempt in 0..2 {
            let link = self.link(pc).await?;
            match link.request(request.clone(), wait).await {
                Ok(Reply::Error { message }) => return Err(CoreError::Pc { reason: message }),
                Ok(reply) => return Ok(reply),
                Err(po_link::LinkError::Closed) if attempt == 0 => {
                    lock(&self.links).remove(pc);
                }
                Err(e) => return Err(CoreError::Unreachable { reason: e.to_string() }),
            }
        }
        Err(CoreError::Unreachable { reason: "connection lost".into() })
    }

    /// Follows a session until told to stop: the snapshot or the missed events, then the
    /// events; after a cut, from where it stopped.
    async fn follow(self: Arc<Self>, pc: String, key: String, mut stop: tokio::sync::watch::Receiver<bool>) {
        let mut conversation = Conversation::default();
        let mut epoch: Option<String> = None;
        let mut seq = 0u64;
        let mut backoff = Duration::from_millis(500);
        while !*stop.borrow() {
            let link = match self.link(&pc).await {
                Ok(link) => link,
                Err(_) => {
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {}
                        _ = stop.changed() => return,
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(15));
                    continue;
                }
            };
            let Ok(mut feed) = link.subscribe(&Subscribe { session: key.clone(), epoch: epoch.clone(), since: seq, live: true }).await else {
                tokio::time::sleep(backoff).await;
                continue;
            };
            backoff = Duration::from_millis(500);
            let mut last_sent = std::time::Instant::now() - Duration::from_secs(1);
            let mut dirty = false;
            loop {
                // Changes are sent at most every 50 ms: a fast model sends a hundred fragments a
                // second, the screen needs twenty.
                let tick = tokio::time::sleep(Duration::from_millis(50));
                tokio::select! {
                    item = feed.recv() => match item {
                        Some(Feed::Snapshot { epoch: e, seq: s, conversation: c }) => {
                            epoch = Some(e);
                            seq = s;
                            // Applied as a reset: every row is new to the screen.
                            conversation.apply(&Event::Reset { conversation: c });
                            dirty = true;
                        }
                        Some(Feed::Event { seq: s, event }) => {
                            if s <= seq {
                                continue;
                            }
                            seq = s;
                            self.alert(&pc, &key, &event, &conversation);
                            conversation.apply(&event);
                            dirty = true;
                        }
                        Some(Feed::Gone { reason }) => {
                            if reason == "lagged" {
                                break;
                            }
                            conversation.apply(&Event::Closed);
                            self.send_update(&pc, &key, &mut conversation);
                            return;
                        }
                        None => break,
                    },
                    _ = tick, if dirty => {}
                    _ = stop.changed() => return,
                }
                if dirty && last_sent.elapsed() >= Duration::from_millis(50) {
                    self.send_update(&pc, &key, &mut conversation);
                    dirty = false;
                    last_sent = std::time::Instant::now();
                }
            }
            if dirty {
                self.send_update(&pc, &key, &mut conversation);
            }
            // A saved session is shown once: nothing follows.
            if conversation.closed {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                _ = stop.changed() => return,
            }
        }
    }

    fn send_update(&self, pc: &str, key: &str, conversation: &mut Conversation) {
        let from = conversation.take_changes().unwrap_or(conversation.items.len());
        let subagents = conversation.take_subagents_changed();
        if let Some(l) = self.listener() {
            l.on_session(pc.to_owned(), key.to_owned(), SessionUpdate::from_conversation(conversation, from, subagents));
        }
    }

    fn alert(&self, pc: &str, key: &str, event: &Event, before: &Conversation) {
        let alert = match event {
            Event::Approval { tool, summary, .. } => Alert::Approval { tool: tool.clone(), summary: summary.clone() },
            Event::Question { question, .. } => Alert::Question { question: question.clone() },
            Event::Heads { title, text, .. } => Alert::Heads { title: title.clone(), text: text.clone() },
            Event::TurnEnded { error, .. } => Alert::TurnEnded {
                title: before.status.title.clone().unwrap_or_default(),
                error: error.clone(),
                last: before
                    .items
                    .iter()
                    .rev()
                    .find_map(|i| match i {
                        po_wire::Item::Assistant { text, .. } => Some(po_wire::clip(text, 200)),
                        _ => None,
                    })
                    .unwrap_or_default(),
            },
            _ => return,
        };
        if let Some(l) = self.listener() {
            l.on_alert(pc.to_owned(), key.to_owned(), alert);
        }
    }
}

#[uniffi::export]
impl PoCore {
    /// `data_dir`: the app's private folder (older versions kept their secrets there in plain
    /// files: they move to `secrets`). `secrets`: where keys, token and directory state are kept.
    /// `github_api`/`github_web`: GitHub, or a test server in a debug build. `extra_hosts`:
    /// addresses tried for every PC on top of the directory's (`10.0.2.2` in the emulator).
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        device_name: String,
        github_api: String,
        github_web: String,
        extra_hosts: Vec<String>,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, CoreError> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_name("po-core").build().map_err(network)?;
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(network)?;
        migrate(&dir, secrets.as_ref());
        let identity = match secrets.load(IDENTITY.into()).and_then(|b| Identity::from_stored(&b)) {
            Some(identity) => identity,
            None => {
                let identity = Identity::generate();
                if !secrets.save(IDENTITY.into(), identity.to_stored()) {
                    return Err(CoreError::Network { reason: "the secret storage refused the key".into() });
                }
                identity
            }
        };
        let mut config = github::Config::default();
        if !github_api.trim().is_empty() {
            config.api = github_api.trim().trim_end_matches('/').to_owned();
        }
        if !github_web.trim().is_empty() {
            config.web = github_web.trim().trim_end_matches('/').to_owned();
        }
        let phone = {
            let _guard = runtime.enter();
            let mut phone = Phone::new(identity, &device_name, true).map_err(network)?;
            phone.extra_hosts = extra_hosts.iter().filter_map(|h| h.trim().parse().ok()).collect();
            phone
        };
        // Input numbers keep growing across launches: the PC refuses a number already seen.
        let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let inner = Arc::new(Inner {
            secrets,
            config,
            phone,
            listener: Mutex::new(None),
            login: Mutex::new(None),
            pending: Mutex::new(None),
            links: Mutex::new(HashMap::new()),
            connecting: Mutex::new(HashMap::new()),
            followed: Mutex::new(HashMap::new()),
            next_input: AtomicU64::new(millis * 1000),
            cache: dir.join("cache"),
        });
        Ok(Arc::new(Self { runtime, inner }))
    }

    pub fn set_listener(&self, listener: Arc<dyn Listener>) {
        *lock(&self.inner.listener) = Some(listener);
    }

    /// This phone's id in the directory.
    pub fn device_id(&self) -> String {
        self.inner.phone.identity.id()
    }

    /// The account signed in, if any (`resume` first, at launch).
    pub fn account(&self) -> Option<String> {
        lock(&self.inner.login).clone()
    }

    /// At launch: the account remembered, joined again.
    pub fn resume(&self) -> Result<Option<String>, CoreError> {
        let Some(token) = self.inner.stored_token() else { return Ok(None) };
        let inner = self.inner.clone();
        match self.runtime.block_on(async move { inner.attach(token).await }) {
            Ok(login) => Ok(Some(login)),
            Err(CoreError::SignedOut) => {
                self.inner.secrets.remove(GITHUB.into());
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Starts signing in: the page to open and the code to type there.
    pub fn sign_in_start(&self) -> Result<SignIn, CoreError> {
        let config = self.inner.config.clone();
        let code = self.runtime.block_on(async move { github::device_start(&github::http(), &config, github::SCOPE).await }).map_err(network)?;
        let out = SignIn { url: code.url.clone(), code: code.user_code.clone() };
        *lock(&self.inner.pending) = Some(code);
        Ok(out)
    }

    /// Waits until the code is entered: the account, joined.
    pub fn sign_in_wait(&self) -> Result<String, CoreError> {
        let code = lock(&self.inner.pending).take().ok_or(CoreError::SignedOut)?;
        let inner = self.inner.clone();
        self.runtime.block_on(async move {
            let token = github::device_wait(&github::http(), &inner.config, &code).await.map_err(|e| match e {
                github::Error::Denied => CoreError::Denied,
                github::Error::Expired => CoreError::Expired,
                other => network(other),
            })?;
            let body = serde_json::json!({"api": inner.config.api, "token": token}).to_string();
            if !inner.secrets.save(GITHUB.into(), body.into_bytes()) {
                return Err(CoreError::Network { reason: "the secret storage refused the token".into() });
            }
            inner.attach(token).await
        })
    }

    /// Signs out: this phone leaves the account's directory, its token is forgotten.
    pub fn sign_out(&self) {
        for (_, f) in lock(&self.inner.followed).drain() {
            let _ = f.stop.send(true);
        }
        for (_, link) in lock(&self.inner.links).drain() {
            link.close();
        }
        let inner = self.inner.clone();
        self.runtime.block_on(async move { inner.phone.detach(true).await });
        self.inner.secrets.remove(GITHUB.into());
        self.inner.secrets.remove(DIRECTORY.into());
        *lock(&self.inner.login) = None;
    }

    /// The account's PCs, the directory read again. `ready` is false while no PC has accepted
    /// this phone yet (the first PC to come online does it).
    pub fn pcs(&self) -> Result<PcList, CoreError> {
        let inner = self.inner.clone();
        let (devices, ready) = self.runtime.block_on(async move { inner.phone.pcs().await }).map_err(network)?;
        let links = lock(&self.inner.links);
        Ok(PcList {
            ready,
            pcs: devices
                .into_iter()
                .filter(|d| d.kind == Kind::Pc)
                .map(|d| PcInfo {
                    connected: links.get(&d.id).is_some_and(|l| !l.is_closed()),
                    reachable: d.addresses.is_some(),
                    id: d.id,
                    name: d.name,
                    seen: d.updated,
                })
                .collect(),
        })
    }

    /// Connects to `pc` (if not already); the address that answered.
    pub fn connect(&self, pc: String) -> Result<String, CoreError> {
        let inner = self.inner.clone();
        self.runtime.block_on(async move { inner.link(&pc).await.map(|l| l.remote().to_string()) })
    }

    pub fn disconnect(&self, pc: String) {
        if let Some(link) = lock(&self.inner.links).remove(&pc) {
            link.close();
        }
    }

    pub fn projects(&self, pc: String) -> Result<Vec<ProjectRec>, CoreError> {
        match self.call(&pc, Request::Projects, 20)? {
            Reply::Projects { projects } => Ok(projects.into_iter().map(ProjectRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Adds a folder of the PC to the projects (`create`: made first, with git if `git`).
    pub fn project_add(&self, pc: String, path: String, name: Option<String>, create: bool, git: bool) -> Result<String, CoreError> {
        self.done(&pc, Request::ProjectAdd { path, name, create, git }, 60)
    }

    /// Renames a project or gives it a colour or an icon (empty: the app's choice).
    pub fn project_edit(&self, pc: String, path: String, name: Option<String>, color: Option<String>, icon: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::ProjectEdit { path, name, color, icon }, 20)
    }

    /// Takes a project off the list; its folder and sessions stay.
    pub fn project_remove(&self, pc: String, path: String) -> Result<String, CoreError> {
        self.done(&pc, Request::ProjectRemove { path }, 20)
    }

    /// The models the PC can start, described in full (all engines).
    pub fn models(&self, pc: String) -> Result<Vec<ModelChoiceRec>, CoreError> {
        match self.call(&pc, Request::Models, 30)? {
            Reply::Models { models } => Ok(models.into_iter().map(ModelChoiceRec::from).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// The model packs of the PC.
    pub fn packs(&self, pc: String) -> Result<PacksRec, CoreError> {
        match self.call(&pc, Request::Packs, 20)? {
            Reply::Packs { packs, roles } => Ok(PacksRec { packs: packs.into_iter().map(PackRec::from).collect(), roles }),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// How reliable each model has been per kind of task, as the PC saw it.
    pub fn reliability(&self, pc: String) -> Result<ReliabilityBookRec, CoreError> {
        match self.call(&pc, Request::Reliability, 20)? {
            Reply::Reliability { entries, roles, role_labels } => {
                Ok(ReliabilityBookRec { entries: entries.into_iter().map(ReliabilityRec::from).collect(), roles, role_labels })
            }
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Creates (`id` empty) or changes a pack; its Hugging Face models are downloaded after.
    /// Answers its identifier.
    pub fn pack_save(&self, pc: String, pack: PackRec) -> Result<String, CoreError> {
        self.done(&pc, Request::PackSave { pack: pack.into() }, 30)
    }

    /// Removes a pack; its models stay on the PC.
    pub fn pack_remove(&self, pc: String, id: String) -> Result<String, CoreError> {
        self.done(&pc, Request::PackRemove { id }, 20)
    }

    /// Loads a model on the PC from the cockpit (the default one without `id`); its progress comes
    /// with [`Self::usage`].
    pub fn load_model(&self, pc: String, id: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::LoadModel { id, mode: None }, 20)
    }

    /// The same with models already loaded: `beside` keeps them, `replace` stops them first.
    pub fn load_model_as(&self, pc: String, id: String, mode: String) -> Result<String, CoreError> {
        self.done(&pc, Request::LoadModel { id: Some(id), mode: Some(mode) }, 20)
    }

    /// Every engine of the PC, installed or serving, with its models.
    pub fn engines(&self, pc: String) -> Result<Vec<EngineRec>, CoreError> {
        match self.call(&pc, Request::Engines, 20)? {
            Reply::Engines { engines, .. } => {
                self.keep(&pc, "engines", &engines);
                Ok(engines.into_iter().map(EngineRec::from).collect())
            }
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Po installs an engine itself (the version it checked, or the latest stable one).
    pub fn engine_install(&self, pc: String, kind: String, latest: bool) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineInstall { kind, latest, newest: false, release: None }, 60)
    }

    /// Po installs this release of the engine exactly (one of [`Self::engine_releases`]).
    pub fn engine_install_release(&self, pc: String, kind: String, release: String) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineInstall { kind, latest: false, newest: false, release: Some(release) }, 60)
    }

    /// Every release of the engine its makers published, newest first, with what Po knows of each.
    pub fn engine_releases(&self, pc: String, kind: String) -> Result<Vec<EngineReleaseRec>, CoreError> {
        match self.call(&pc, Request::EngineReleases { kind }, 40)? {
            Reply::EngineReleases { releases } => Ok(releases.into_iter().map(EngineReleaseRec::from).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Po installs llama.cpp's newest build (a nightly: the latest changes, checked by no one yet).
    pub fn engine_install_newest(&self, pc: String, kind: String) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineInstall { kind, latest: false, newest: true, release: None }, 60)
    }

    /// Where the install of an engine stands (`None`: none ran since the PC started).
    pub fn engine_task(&self, pc: String, kind: String) -> Result<Option<EngineTaskRec>, CoreError> {
        match self.call(&pc, Request::EngineTask { kind }, 15)? {
            Reply::EngineTask { task } => Ok(task.map(EngineTaskRec::from)),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Uses a version Po installed, or the engine found on the PC again (`folder` none).
    /// GGUF models on Hugging Face matching `query` (searched by the PC).
    pub fn model_search(&self, pc: String, query: String) -> Result<Vec<ModelFoundRec>, CoreError> {
        match self.call(&pc, Request::ModelSearch { query }, 60)? {
            Reply::ModelFound { found } => Ok(found.into_iter().map(|f| ModelFoundRec { repo: f.repo, file: f.file, bytes: f.bytes, fit: f.fit, installed: f.installed }).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Downloads one of them on the PC (followed as the model download, kind "model").
    pub fn model_download_file(&self, pc: String, repo: String, file: String) -> Result<String, CoreError> {
        self.done(&pc, Request::ModelDownloadFile { repo, file }, 30)
    }

    /// A model's own settings, as the user set them.
    pub fn model_settings(&self, pc: String, model: String) -> Result<Vec<ModelSettingRec>, CoreError> {
        match self.call(&pc, Request::ModelSettings { model }, 15)? {
            Reply::ModelSettings { values } => Ok(values.into_iter().map(|v| ModelSettingRec { key: v.key, value: v.value }).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Sets one of them (`value` empty: Po decides again); what the PC says of it.
    pub fn model_setting_set(&self, pc: String, model: String, key: String, value: String) -> Result<String, CoreError> {
        self.done(&pc, Request::ModelSettingSet { model, key, value }, 15)
    }

    /// Where an engine Po did not find is (a folder holding it, or its executable).
    pub fn engine_locate(&self, pc: String, kind: String, path: String) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineLocate { kind, path }, 30)
    }

    /// Uses this install of the engine (one of its `versions`).
    pub fn engine_select(&self, pc: String, kind: String, path: String) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineSelect { kind, path }, 20)
    }

    /// Po's own install of `kind` follows Po's recommended version, or stays as it is.
    pub fn engine_auto_update(&self, pc: String, kind: String, on: bool) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineAutoUpdate { kind, on }, 20)
    }

    pub fn engine_use(&self, pc: String, kind: String, folder: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineUse { kind, folder }, 20)
    }

    /// The engines as the PC last said them, from the phone itself: at once, `None` never asked.
    pub fn engines_cached(&self, pc: String) -> Option<Vec<EngineRec>> {
        self.kept::<Vec<po_wire::EngineInfo>>(&pc, "engines").map(|e| e.into_iter().map(EngineRec::from).collect())
    }

    /// The Studio as the PC last said it, from the phone itself: at once, `None` never asked.
    pub fn studio_cached(&self, pc: String) -> Option<StudioRec> {
        self.kept::<po_wire::StudioInfo>(&pc, "studio").map(Into::into)
    }

    /// The Studio: gallery, workflows, models, ComfyUI's state.
    pub fn studio(&self, pc: String) -> Result<StudioRec, CoreError> {
        match self.call(&pc, Request::Studio, 30)? {
            Reply::Studio { studio } => {
                self.keep(&pc, "studio", &*studio);
                Ok((*studio).into())
            }
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// The generation running, as it goes; its preview image when newer than `preview`.
    pub fn studio_live(&self, pc: String, preview: u32) -> Result<StudioLiveReply, CoreError> {
        use base64::Engine;
        match self.call(&pc, Request::StudioLive { preview }, 15)? {
            Reply::StudioLive { live, image } => Ok(StudioLiveReply {
                live: live.map(|l| (*l).into()),
                image: image.and_then(|i| base64::engine::general_purpose::STANDARD.decode(i).ok()),
            }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// A small JPEG of a generated file.
    pub fn studio_thumb(&self, pc: String, path: String) -> Result<Vec<u8>, CoreError> {
        use base64::Engine;
        let text = self.done(&pc, Request::StudioThumb { path }, 60)?;
        base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| CoreError::Pc { reason: e.to_string() })
    }

    /// A generated file itself, to play it.
    pub fn studio_file(&self, pc: String, path: String) -> Result<Vec<u8>, CoreError> {
        use base64::Engine;
        let text = self.done(&pc, Request::StudioFile { path }, 120)?;
        base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| CoreError::Pc { reason: e.to_string() })
    }

    /// Generates from the Studio; the image is a file of the PC or bytes from the phone.
    #[allow(clippy::too_many_arguments)]
    pub fn studio_generate(
        &self,
        pc: String,
        prompt: String,
        negative: Option<String>,
        workflow: Option<String>,
        image: Option<String>,
        bytes: Option<Vec<u8>>,
        name: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        seconds: Option<u32>,
        sound: Option<String>,
        tuning: StudioTuningRec,
    ) -> Result<String, CoreError> {
        use base64::Engine;
        let data = bytes.map(|b| base64::engine::general_purpose::STANDARD.encode(b));
        let StudioTuningRec { steps, cfg, seed, fps, models } = tuning;
        let models = models.into_iter().map(|m| (m.from, m.to)).collect();
        self.done(&pc, Request::StudioGenerate { prompt, negative, workflow, image, data, name, width, height, seconds, sound, steps, cfg, seed, fps, models }, 60)
    }

    /// Adds a sound to a video of the gallery (MMAudio), on the PC.
    pub fn studio_add_sound(&self, pc: String, path: String, sound: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioAddSound { path, sound }, 30)
    }

    /// Adds a workflow to the Studio (ComfyUI JSON); the answer is its name.
    pub fn studio_import_workflow(&self, pc: String, name: String, text: String) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioImportWorkflow { name, text }, 30)
    }

    /// Po installs ComfyUI (followed with `engine_task(pc, "comfyui")`).
    pub fn studio_install_comfy(&self, pc: String) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioInstallComfy, 30)
    }

    /// The Studio uses a ComfyUI Po installed (`folder`), or the user's own again (none).
    pub fn studio_use_comfy(&self, pc: String, folder: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioUseComfy { folder }, 30)
    }

    pub fn studio_remove(&self, pc: String, path: String) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioRemove { path }, 20)
    }

    /// The models a workflow lacks, and where Po finds them on Hugging Face.
    pub fn studio_sources(&self, pc: String, workflow: String) -> Result<Vec<StudioSourceRec>, CoreError> {
        match self.call(&pc, Request::StudioSources { workflow }, 120)? {
            Reply::StudioSources { sources } => Ok(sources
                .into_iter()
                .map(|s| StudioSourceRec { file: s.file, kind: s.kind, folder: s.folder, repo: s.repo, bytes: s.bytes, error: s.error })
                .collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Downloads them on the PC (or one `file` from the `url` the user gives); followed with
    /// `engine_task(pc, "studio-models")`.
    pub fn studio_fetch_models(&self, pc: String, workflow: String, file: Option<String>, url: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::StudioFetchModels { workflow, file, url }, 30)
    }

    /// What a support request for an engine's version (`llama.cpp`, `strata`, `comfyui`) would send.
    pub fn support_draft(&self, pc: String, kind: String, extra: String) -> Result<SupportDraftRec, CoreError> {
        match self.call(&pc, Request::SupportDraft { kind, extra }, 60)? {
            Reply::SupportDraft { title, body, repo } => Ok(SupportDraftRec { title, body, repo }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Whether an engine's version is supported by Po, and the issue already asking for it.
    /// An engine's health, checked now (its program, its cards, its models, its ports, its version).
    pub fn engine_health(&self, pc: String, kind: String) -> Result<Vec<HealthCheckRec>, CoreError> {
        match self.call(&pc, Request::EngineHealth { kind }, 150)? {
            Reply::EngineHealth { checks } => Ok(checks.into_iter().map(|c| HealthCheckRec { label: c.label, ok: c.ok, detail: c.detail, fix: c.fix }).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn support_status(&self, pc: String, kind: String) -> Result<SupportStatusRec, CoreError> {
        match self.call(&pc, Request::SupportStatus { kind }, 30)? {
            Reply::SupportStatus { version, checked, supported, issue } => Ok(SupportStatusRec { version, checked, supported, issue }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Sends it from the PC (Po's GitHub connection).
    pub fn support_send(&self, pc: String, kind: String, extra: String) -> Result<SupportSentRec, CoreError> {
        match self.call(&pc, Request::SupportSend { kind, extra }, 60)? {
            Reply::SupportSent { url, new, login_url, login_code } => Ok(SupportSentRec { url, new, login_url, login_code }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// The models Po recommends for this PC and can download.
    pub fn model_offers(&self, pc: String) -> Result<Vec<ModelOfferRec>, CoreError> {
        match self.call(&pc, Request::ModelOffers, 30)? {
            Reply::ModelOffers { offers } => Ok(offers.into_iter().map(ModelOfferRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Po downloads a recommended model (followed with `engine_task(pc, "model")`).
    pub fn model_download(&self, pc: String, id: String, quant: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::ModelDownload { id, quant }, 60)
    }

    /// Removes a version Po installed (never the one in use).
    pub fn engine_remove(&self, pc: String, kind: String, folder: String) -> Result<String, CoreError> {
        self.done(&pc, Request::EngineRemove { kind, folder }, 60)
    }

    /// The folders in `path` on the PC, or where to start.
    /// Po's identities on the PC.
    pub fn identities(&self, pc: String) -> Result<Vec<IdentityRec>, CoreError> {
        match self.call(&pc, Request::Identities, 20)? {
            Reply::Identities { identities } => Ok(identities
                .into_iter()
                .map(|i| IdentityRec { id: i.id, label: i.label, user: i.user, key: i.key, password: i.password })
                .collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Adds an identity (`id` none) or changes one; the answer is its id. `password`: none keeps
    /// it, empty forgets it.
    pub fn identity_save(&self, pc: String, id: Option<String>, label: String, user: String, key: Option<String>, password: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::IdentitySave { id, label, user, key, password }, 20)
    }

    pub fn identity_remove(&self, pc: String, id: String) -> Result<String, CoreError> {
        self.done(&pc, Request::IdentityRemove { id }, 20)
    }

    /// Po's keychain on the PC.
    pub fn keys(&self, pc: String) -> Result<Vec<KeyRec>, CoreError> {
        match self.call(&pc, Request::Keys, 20)? {
            Reply::Keys { keys } => Ok(keys.into_iter().map(KeyRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Adds a private key: its text (a file of the phone) or a file of the PC (`path`).
    pub fn key_import(&self, pc: String, label: String, text: Option<String>, path: Option<String>, passphrase: Option<String>) -> Result<KeyImportRec, CoreError> {
        match self.call(&pc, Request::KeyImport { label, text, path, passphrase }, 30)? {
            Reply::KeyImported { key, need } => Ok(KeyImportRec { key: key.map(KeyRec::from), need }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn key_remove(&self, pc: String, id: String) -> Result<String, CoreError> {
        self.done(&pc, Request::KeyRemove { id }, 20)
    }

    /// The folders of the PC and the files there that may be private keys (`~/.ssh` first).
    pub fn browse_keys(&self, pc: String, path: Option<String>) -> Result<Vec<PlaceRec>, CoreError> {
        match self.call(&pc, Request::Browse { path, images: false, keys: true }, 20)? {
            Reply::Places { places } => Ok(places.into_iter().map(PlaceRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn browse(&self, pc: String, path: Option<String>, images: bool) -> Result<Vec<PlaceRec>, CoreError> {
        match self.call(&pc, Request::Browse { path, images, keys: false }, 20)? {
            Reply::Places { places } => Ok(places.into_iter().map(PlaceRec::from).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// A project's icon or background (`kind`): `bytes` from the phone, or `source` on the PC, or
    /// cleared (neither). The answer: "512x512 800x600", the size that suits it then the image's own.
    pub fn project_image(&self, pc: String, path: String, kind: String, name: String, bytes: Option<Vec<u8>>, source: Option<String>) -> Result<String, CoreError> {
        use base64::Engine;
        let data = bytes.map(|b| base64::engine::general_purpose::STANDARD.encode(b));
        self.done(&pc, Request::ProjectImage { path, kind, name, data, source }, 120)
    }

    /// Connects a network share with its user and password (`remember`: the PC keeps them).
    pub fn share_connect(&self, pc: String, path: String, user: Option<String>, password: Option<String>, remember: bool) -> Result<String, CoreError> {
        self.done(&pc, Request::ShareConnect { path, user, password, remember }, 60)
    }

    /// Reads an address in Auto mode on the PC and asks the machine what it offers.
    pub fn remote_probe(&self, pc: String, address: String) -> Result<RemoteProbeRec, CoreError> {
        match self.call(&pc, Request::RemoteProbe { address }, 20)? {
            Reply::RemoteProbe { probe } => Ok(probe.into()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Connects the PC to a remote folder; `add`: it becomes a project. The state says what is
    /// missing (a key to accept, a password) to ask and try again.
    #[allow(clippy::too_many_arguments)]
    pub fn remote_connect(
        &self,
        pc: String,
        spec: RemoteSpecRec,
        secret: Option<String>,
        remember: bool,
        trust: Option<String>,
        add: bool,
        name: Option<String>,
    ) -> Result<RemoteStateRec, CoreError> {
        let request = Request::RemoteConnect { spec: spec.into(), secret, remember, trust, add, name };
        match self.call(&pc, request, 60)? {
            Reply::Remote { state } => Ok(state.into()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// The folders of a remote machine in `path` (its home without), `..` first.
    pub fn remote_browse(&self, pc: String, spec: RemoteSpecRec, path: Option<String>) -> Result<Vec<PlaceRec>, CoreError> {
        match self.call(&pc, Request::RemoteBrowse { spec: spec.into(), path }, 40)? {
            Reply::Places { places } => Ok(places.into_iter().map(PlaceRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn sessions(&self, pc: String, project: Option<String>) -> Result<Vec<SessionRec>, CoreError> {
        match self.call(&pc, Request::Sessions { project }, 20)? {
            Reply::Sessions { sessions } => Ok(sessions.into_iter().map(SessionRec::from).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Follows a session: its updates come through [`Listener::on_session`].
    pub fn open(&self, pc: String, key: String) {
        let (tx, rx) = tokio::sync::watch::channel(false);
        if let Some(old) = lock(&self.inner.followed).insert((pc.clone(), key.clone()), Followed { stop: tx }) {
            let _ = old.stop.send(true);
        }
        self.runtime.spawn(self.inner.clone().follow(pc, key, rx));
    }

    /// Stops following a session (the session goes on on the PC).
    pub fn close_view(&self, pc: String, key: String) {
        if let Some(f) = lock(&self.inner.followed).remove(&(pc, key)) {
            let _ = f.stop.send(true);
        }
    }

    /// Acts on a session: what the PC answered.
    pub fn send(&self, pc: String, key: String, input: InputRec) -> Result<String, CoreError> {
        let id = self.inner.next_input.fetch_add(1, Ordering::Relaxed);
        match self.call(&pc, Request::Input { session: key, id, input: input.into() }, 140)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn menu(&self, pc: String, key: String, line: String) -> Result<Option<MenuRec>, CoreError> {
        match self.call(&pc, Request::Menu { session: key, line }, 60)? {
            Reply::Menu { menu } => Ok(menu.map(MenuRec::from)),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn commands(&self, pc: String, key: String) -> Result<Vec<CommandRec>, CoreError> {
        match self.call(&pc, Request::Commands { session: key }, 20)? {
            Reply::Commands { commands } => Ok(commands.into_iter().map(|c| CommandRec { name: c.name, description: c.description }).collect()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Opens a session in `project` on `pc`, without a terminal; its key.
    pub fn new_session(&self, pc: String, project: String, prompt: Option<String>) -> Result<String, CoreError> {
        match self.call(&pc, Request::NewSession { project, prompt }, 90)? {
            Reply::Session { key } => Ok(key),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// A new conversation from the start of `session`: the user's first `users` messages and
    /// what answered them, copied on the PC; its key (`saved:<id>`), to open it.
    pub fn fork(&self, pc: String, session: String, users: u32) -> Result<String, CoreError> {
        match self.call(&pc, Request::Fork { session, users }, 30)? {
            Reply::Session { key } => Ok(key),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Po Labs on the PC, for its own screen: notebook, state, sessions to follow.
    pub fn labs(&self, pc: String) -> Result<LabsOverviewRec, CoreError> {
        match self.call(&pc, Request::Labs, 15)? {
            Reply::Labs { labs } => Ok(LabsOverviewRec::from(&*labs)),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// An action on Po Labs from its screen (see `po_wire::Request::LabsAct`); what the PC said.
    pub fn labs_act(&self, pc: String, action: String, id: Option<u32>, text: Option<String>) -> Result<String, CoreError> {
        match self.call(&pc, Request::LabsAct { action, id, text }, 30)? {
            Reply::Done { text } => Ok(text),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Tries a change of Po Labs set aside (by its `head`) in a session of its own; its key.
    pub fn labs_test_parked(&self, pc: String, head: String) -> Result<String, CoreError> {
        match self.call(&pc, Request::LabsTest { head: Some(head) }, 90)? {
            Reply::Session { key } => Ok(key),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Tries the change of Po Labs on trial in a session of its own, on its build; its key.
    pub fn labs_test(&self, pc: String) -> Result<String, CoreError> {
        match self.call(&pc, Request::LabsTest { head: None }, 90)? {
            Reply::Session { key } => Ok(key),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Opens a saved session again (or finds it open); its key.
    pub fn resume_session(&self, pc: String, saved: String) -> Result<String, CoreError> {
        match self.call(&pc, Request::Resume { saved }, 90)? {
            Reply::Session { key } => Ok(key),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Ends a session opened from the phone.
    pub fn close_session(&self, pc: String, key: String) -> Result<String, CoreError> {
        match self.call(&pc, Request::Close { session: key }, 20)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// The phone changed networks (Wi-Fi to mobile data, or the network went): a new socket, and
    /// every link made again at once - the address that answered may not be reachable from the
    /// new network (a PC's local address, seen from mobile data), and waiting for the old link to
    /// time out would leave the screen frozen half a minute. The sessions followed resume from
    /// the last event they had.
    pub fn network_changed(&self) {
        let _guard = self.runtime.enter();
        self.inner.phone.network_changed();
        let links: Vec<(String, Arc<Link>)> = lock(&self.inner.links).drain().collect();
        for (pc, link) in links {
            link.close();
            if let Some(l) = self.inner.listener() {
                l.on_link(pc, LinkState::Connecting);
            }
        }
    }

    /// Sends a file to the session's folder on the PC (a photo, a document); the `@path` that
    /// attaches it to a message.
    pub fn upload(&self, pc: String, key: String, name: String, data: Vec<u8>) -> Result<String, CoreError> {
        use base64::Engine;
        if data.len() > po_wire::MAX_UPLOAD {
            return Err(CoreError::Pc { reason: format!("> {} MB", po_wire::MAX_UPLOAD / (1024 * 1024)) });
        }
        let data = base64::engine::general_purpose::STANDARD.encode(data);
        match self.call(&pc, Request::Upload { session: key, name, data }, 120)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// An image of a session's conversation (an [`ItemKind::Image`] row's path), as its bytes.
    pub fn image(&self, pc: String, key: String, path: String) -> Result<Vec<u8>, CoreError> {
        use base64::Engine;
        match self.call(&pc, Request::Image { session: key, path }, 60)? {
            Reply::Done { text } => base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .map_err(|e| CoreError::Pc { reason: e.to_string() }),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Speech to text by the PC's own whisper: nothing goes through a third party. `wav`: 16 kHz
    /// mono 16-bit.
    pub fn transcribe(&self, pc: String, wav: Vec<u8>) -> Result<String, CoreError> {
        use base64::Engine;
        let audio = base64::engine::general_purpose::STANDARD.encode(wav);
        match self.call(&pc, Request::Transcribe { audio }, 120)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// What the PC is using now: processor, memory, cards, disks.
    /// The cockpit in one call (sessions, Po Labs, the PC's use). With the stamp of the last
    /// answer, the PC answers once something changes, or after a few seconds for the gauges.
    pub fn cockpit(&self, pc: String, since: Option<String>) -> Result<CockpitRec, CoreError> {
        match self.call(&pc, Request::Cockpit { since }, 20)? {
            Reply::Cockpit { cockpit } => Ok(CockpitRec::from(*cockpit)),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Starts an optimization of a model's settings on the PC (`context` to keep, `full`: every
    /// kind of setting).
    pub fn optimize_start(&self, pc: String, model: String, context: u32, full: bool, vision: bool) -> Result<String, CoreError> {
        self.done(&pc, Request::Optimize { model, context, full, vision }, 20)
    }

    /// Where the optimization stands (none run yet: none).
    pub fn optimize_state(&self, pc: String) -> Result<Option<OptimizeRec>, CoreError> {
        match self.call(&pc, Request::OptimizeState, 20)? {
            Reply::Optimize { state } => Ok(state.map(|s| OptimizeRec::from(*s))),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Keeps the best setting found as the model's own.
    pub fn optimize_apply(&self, pc: String) -> Result<String, CoreError> {
        self.done(&pc, Request::OptimizeApply, 20)
    }

    /// The optimization kept for this model on the PC (none: never optimized there).
    pub fn optimize_saved(&self, pc: String, model: String) -> Result<Option<OptimizeRec>, CoreError> {
        match self.call(&pc, Request::OptimizeSaved { model }, 20)? {
            Reply::Optimize { state } => Ok(state.map(|s| OptimizeRec::from(*s))),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Keeps the best setting of the optimization kept for this model.
    pub fn optimize_apply_saved(&self, pc: String, model: String) -> Result<String, CoreError> {
        self.done(&pc, Request::OptimizeApplySaved { model }, 20)
    }

    /// The kept best of `model` measured again on the engine build used now (after an update).
    pub fn optimize_check(&self, pc: String, model: String) -> Result<String, CoreError> {
        self.done(&pc, Request::OptimizeCheck { model }, 30)
    }

    /// Back to the engine version `model` was optimized with.
    pub fn optimize_engine_back(&self, pc: String, model: String) -> Result<String, CoreError> {
        self.done(&pc, Request::OptimizeEngineBack { model }, 20)
    }

    /// Every optimization kept on the PC, the latest first: the overview of its models.
    pub fn optimizations(&self, pc: String) -> Result<Vec<OptimizeRec>, CoreError> {
        match self.call(&pc, Request::Optimizations, 20)? {
            Reply::Optimizations { list } => Ok(list.into_iter().map(OptimizeRec::from).collect()),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    pub fn optimize_cancel(&self, pc: String) -> Result<String, CoreError> {
        self.done(&pc, Request::OptimizeCancel, 20)
    }

    /// The models measured on the PC (Po's benchmarks), and the measure running.
    pub fn benches(&self, pc: String) -> Result<BenchesRec, CoreError> {
        match self.call(&pc, Request::Benches, 20)? {
            Reply::Benches { benches, running } => Ok(BenchesRec { benches: benches.into_iter().map(BenchRec::from).collect(), running }),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Measures the local model loaded on the PC (in the background).
    pub fn bench_run(&self, pc: String, label: Option<String>) -> Result<String, CoreError> {
        self.done(&pc, Request::BenchRun { label }, 20)
    }

    pub fn usage(&self, pc: String) -> Result<UsageRec, CoreError> {
        match self.call(&pc, Request::Usage, 15)? {
            Reply::Usage { usage } => Ok(usage.into()),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Frees the PC's local model without a session (`po unload`): the answer says what was done.
    /// Unloads the model loaded on `port` (one of [`UsageRec::models`]), or every local model
    /// when `port` is none.
    pub fn unload(&self, pc: String, port: Option<u16>, model: Option<String>) -> Result<String, CoreError> {
        match self.call(&pc, Request::Unload { port, model }, 150)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    /// Removes a saved session from the lists (it goes to the PC's bin of sessions).
    pub fn forget(&self, pc: String, saved: String) -> Result<String, CoreError> {
        match self.call(&pc, Request::Forget { saved }, 20)? {
            Reply::Done { text } => Ok(text),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }
}

impl PoCore {
    /// A request whose answer is a text ([`Reply::Done`]).
    fn done(&self, pc: &str, request: Request, timeout: u64) -> Result<String, CoreError> {
        match self.call(pc, request, timeout)? {
            Reply::Done { text } => Ok(text),
            Reply::Error { message } => Err(CoreError::Pc { reason: message }),
            other => Err(CoreError::Pc { reason: format!("{other:?}") }),
        }
    }

    fn call(&self, pc: &str, request: Request, wait: u64) -> Result<Reply, CoreError> {
        let inner = self.inner.clone();
        let pc = pc.to_owned();
        self.runtime.block_on(async move { inner.request(&pc, request, Duration::from_secs(wait)).await })
    }
}

#[cfg(test)]
mod tests;
