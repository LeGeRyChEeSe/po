//! The model the user starts on the PC - from the phone's cockpit, `po load`, a pack - becomes
//! the model of the open sessions whose own is no longer loaded.
//!
//! A session used to keep the model it was opened with: another one started on the PC loaded
//! unseen, the session still named the old one, and its next message loaded the old one again
//! over it. A start asked by the user is now written down ([`Launched`]); each session looks at
//! it while it rests and before a message, says what is coming, and takes it once it answers.
//!
//! What a session does by itself (a pack giving a role to another model, its own start) is not
//! such a start, and a session whose model is still loaded keeps it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::time::Duration;

use po_agent::Agent;
use po_core::Origin;
use po_i18n::t;
use po_local::activity::{self, Action};
use po_local::prefs::{Launched, LocalPrefs};

use crate::config::ResolvedModel;
use crate::local_ui::LocalManager;
use crate::pack_switch::key;

/// The start this session has dealt with (taken, or the user chose another model since).
static SETTLED: AtomicU64 = AtomicU64::new(0);
/// The start already announced as coming.
static ANNOUNCED: AtomicU64 = AtomicU64::new(0);
/// This session's model is one started on the PC: the default model does not take its place.
static FOLLOWING: AtomicBool = AtomicBool::new(false);
/// The last look at the PC, waiting for the session to take it.
static LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// What runs on the PC, beside what the user started last.
#[derive(Clone)]
struct Look {
    launched: Launched,
    /// The models in memory, by key.
    loaded: Vec<String>,
    loading: bool,
    /// The models served, once the one started answers.
    found: Vec<ResolvedModel>,
}

impl Look {
    fn ready(&self) -> bool {
        self.loaded.contains(&key(&self.launched.model))
    }
}

/// The start this session has not dealt with yet.
fn pending() -> Option<Launched> {
    if po_local::hold::active().is_some() {
        return None;
    }
    LocalPrefs::load().launched.filter(|l| l.at != SETTLED.load(Ordering::Relaxed))
}

/// The user chose this session's model: a start made before that no longer changes it.
pub fn chosen() {
    if let Some(l) = LocalPrefs::load().launched {
        SETTLED.store(l.at, Ordering::Relaxed);
    }
    FOLLOWING.store(false, Ordering::Relaxed);
}

/// Whether the session's model is one started on the PC.
pub fn following() -> bool {
    FOLLOWING.load(Ordering::Relaxed)
}

/// Whether `model` is being started, by whichever process.
pub fn is_loading(model: &str) -> bool {
    activity::current().iter().any(|a| a.action == Action::Start && key(&a.model) == key(model))
}

/// A model the user started is loading or loaded, other than `name`: nothing starts `name` over
/// it without being asked.
pub async fn another_started(name: &str) -> bool {
    let Some(launched) = LocalPrefs::load().launched.filter(|l| key(&l.model) != key(name)) else { return false };
    is_loading(&launched.model) || loaded_keys().await.contains(&key(&launched.model))
}

async fn loaded_keys() -> Vec<String> {
    crate::running::loaded().await.iter().map(|m| key(&m.id)).collect()
}

async fn look(launched: Launched) -> Look {
    let loaded = loaded_keys().await;
    let mut look = Look { loading: is_loading(&launched.model), launched, loaded, found: Vec::new() };
    if look.ready() {
        look.found = crate::config::discover_local().await;
    }
    look
}

/// Looks in the background, once a process: the session never waits for the servers to answer.
pub fn watch() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        tokio::spawn(async {
            loop {
                let seen = match pending() {
                    Some(launched) => Some(look(launched).await),
                    None => None,
                };
                // Every two seconds while a start is under way, less otherwise.
                let quiet = seen.as_ref().is_none_or(Look::ready);
                *LOOK.lock().unwrap_or_else(|e| e.into_inner()) = seen;
                tokio::time::sleep(Duration::from_secs(if quiet { 4 } else { 2 })).await;
            }
        });
    });
}

/// Where the session stands towards the model started.
#[derive(Debug, PartialEq)]
enum Stand {
    /// Its own model answers (or is not local), or nothing comes: kept.
    Keep,
    Coming,
    Take,
}

fn stand(agent: &Agent, look: &Look) -> Stand {
    let own = agent.session_model();
    if own.as_ref().is_some_and(|m| !m.origin.is_local()) {
        return Stand::Keep;
    }
    let same = own.as_ref().is_some_and(|m| key(&m.id) == key(&look.launched.model));
    if !same && own.is_some_and(|m| look.loaded.contains(&key(&m.id))) {
        return Stand::Keep;
    }
    if look.ready() {
        Stand::Take
    } else if look.loading {
        Stand::Coming
    } else {
        Stand::Keep
    }
}

/// Between two turns: says that the model started on the PC is coming, then takes it once it
/// answers. What to tell the user, and whether the session's model changed.
pub fn poll(agent: &mut Agent, local: &mut LocalManager) -> Option<(String, bool)> {
    let look = LOOK.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    if look.launched.at == SETTLED.load(Ordering::Relaxed) {
        return None;
    }
    match stand(agent, &look) {
        Stand::Keep => None,
        Stand::Coming => {
            if ANNOUNCED.swap(look.launched.at, Ordering::Relaxed) == look.launched.at {
                return None;
            }
            Some((t!("follow.coming", model = named(&look.launched)), false))
        }
        Stand::Take => take(agent, local, &look).map(|text| (text, true)),
    }
}

/// The user cancelled the wait.
#[derive(Debug)]
pub struct Cancelled;

/// Before a message: a model the user started is waited for rather than another loaded over it.
/// What to tell them, if the session's model changed.
pub async fn before_message(agent: &mut Agent, local: &mut LocalManager) -> Result<Option<String>, Cancelled> {
    let Some(launched) = pending() else { return Ok(None) };
    let mut now = look(launched.clone()).await;
    if stand(agent, &now) == Stand::Coming {
        wait(&launched.model).await?;
        now = look(launched).await;
    }
    Ok(if stand(agent, &now) == Stand::Take { take(agent, local, &now) } else { None })
}

/// Waits while `model` is being started by another process (shown as any load is).
pub async fn wait(model: &str) -> Result<(), Cancelled> {
    while is_loading(model) {
        if po_tui::load_cancel_requested() {
            return Err(Cancelled);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Ok(())
}

/// "Qwen3.8 Flash Next (pack Qwen Family)".
fn named(launched: &Launched) -> String {
    let model = po_tui::model_label(&launched.model);
    match crate::packs_cmd::active().filter(|p| key(&p.default) == key(&launched.model)) {
        Some(pack) => t!("follow.with_pack", model = model, pack = pack.name),
        None => model,
    }
}

fn take(agent: &mut Agent, local: &mut LocalManager, look: &Look) -> Option<String> {
    // A session just opened again: the model it had, not the only one its router found.
    let before = match SETTLED.load(Ordering::Relaxed) {
        0 => agent.settings.last_model.clone().or_else(|| agent.settings.model.clone()),
        _ => agent.session_model().map(|m| m.id),
    };
    let pack = crate::packs_cmd::active().filter(|p| key(&p.default) == key(&look.launched.model));
    let pack_changed = agent.pack().map(|p| &p.id) != pack.as_ref().map(|p| &p.id);
    let id = register(agent, &look.found, &look.launched.model)?;
    agent.set_pack(pack);
    agent.router_mut().enable_model(&id);
    agent.router_mut().pin(Some(id.clone()));
    local.auto = false;
    SETTLED.store(look.launched.at, Ordering::Relaxed);
    FOLLOWING.store(true, Ordering::Relaxed);
    // The same model started again, its pack too: nothing changed for the user.
    if before.as_deref() == Some(id.as_str()) && !pack_changed {
        return None;
    }
    Some(t!("follow.taken", model = named(&look.launched)))
}

/// Puts the models `found` in the router - the ones served now, at the address they are served
/// at - and takes out those Po's engines no longer serve. The router's name for `wanted`.
fn register(agent: &mut Agent, found: &[ResolvedModel], wanted: &str) -> Option<String> {
    let id = found.iter().find(|m| key(&m.spec.id) == key(wanted)).map(|m| m.spec.id.clone())?;
    let gone: Vec<String> = agent
        .router()
        .models()
        .iter()
        .filter(|m| po_port(m).is_some() && !found.iter().any(|f| f.spec.id == m.id))
        .map(|m| m.id.clone())
        .collect();
    for model in &gone {
        agent.router_mut().remove_model(model);
    }
    for model in found {
        let known = agent.router().get(&model.spec.id).is_some_and(|m| m.origin == model.spec.origin);
        if !known {
            agent.attach(model.spec.id.clone(), crate::chat::build_provider(model));
            agent.router_mut().add_model(model.spec.clone());
        }
    }
    crate::engines_ops::apply_session_defaults(agent, &LocalPrefs::load());
    Some(id)
}

/// The port of Po's own engines this model is known at, if it is one of theirs.
fn po_port(model: &po_core::ModelSpec) -> Option<u16> {
    match &model.origin {
        Origin::Local { endpoint, .. } => crate::running::port_of(endpoint).filter(|p| crate::engine_share::po_ports().contains(p)),
        _ => None,
    }
}

/// `id` chosen while it already runs on the PC, whoever started it: the session takes it as it
/// is - nothing is stopped, nothing loaded again. One being started is waited for. `None` when
/// it does not run: the router then no longer claims it does.
pub async fn use_running(agent: &mut Agent, id: &str) -> Result<Option<String>, Cancelled> {
    wait(id).await?;
    let loaded = crate::running::loaded().await;
    if loaded.iter().any(|m| key(&m.id) == key(id)) {
        let found = crate::config::discover_local().await;
        return Ok(register(agent, &found, id));
    }
    // Known at an address that now serves another model: its requests went to that one.
    let stale: Vec<String> = agent
        .router()
        .models()
        .iter()
        .filter(|m| key(&m.id) == key(id))
        .filter(|m| po_port(m).is_some_and(|port| loaded.iter().any(|l| l.port == port)))
        .map(|m| m.id.clone())
        .collect();
    for model in stale {
        agent.router_mut().remove_model(&model);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_core::{Capabilities, ModelSpec, Pricing, Tier};
    use po_router::{BudgetMode, Router};

    fn spec(id: &str, port: u16) -> ModelSpec {
        ModelSpec {
            id: id.into(),
            display_name: id.into(),
            origin: Origin::Local { backend: "strata".into(), endpoint: format!("http://127.0.0.1:{port}/v1") },
            tier: Tier::Strong,
            capabilities: Capabilities { tools: true, ..Default::default() },
            context_window: 4096,
            max_output_tokens: 1024,
            pricing: Pricing::FREE,
        }
    }

    fn agent(models: Vec<ModelSpec>, pinned: &str) -> Agent {
        let mut agent = Agent::new(
            Router::new(models, BudgetMode::Balanced),
            po_tools::Registry::with_builtins(),
            po_tools::ToolContext::new(po_tools::Workspace::new(std::path::Path::new("."))),
            "system",
            std::sync::Arc::new(po_agent::ReadOnly),
        );
        agent.router_mut().pin(Some(pinned.into()));
        agent
    }

    fn seen(loaded: &[&str], loading: bool) -> Look {
        Look { launched: Launched { model: "flash".into(), at: 7 }, loaded: loaded.iter().map(|m| key(m)).collect(), loading, found: Vec::new() }
    }

    #[test]
    fn a_session_follows_what_the_user_starts_only_once_its_own_model_is_gone() {
        let a = agent(vec![spec("qwen4", 18090)], "qwen4");
        assert_eq!(stand(&a, &seen(&[], true)), Stand::Coming, "its model stopped, another loading");
        assert_eq!(stand(&a, &seen(&["flash"], false)), Stand::Take);
        assert_eq!(stand(&a, &seen(&["flash", "qwen4"], false)), Stand::Keep, "its own still loaded beside it");
        assert_eq!(stand(&a, &seen(&[], false)), Stand::Keep, "a start that failed");
        let cloud = agent(vec![ModelSpec { origin: Origin::Cloud { provider: "x".into() }, ..spec("cloud", 1) }], "cloud");
        assert_eq!(stand(&cloud, &seen(&["flash"], false)), Stand::Keep, "a cloud model chosen stays");
    }

    #[test]
    fn the_model_served_takes_the_place_of_the_one_its_engine_dropped() {
        let mut a = agent(vec![spec("qwen4", 18090), spec("mine", 8080)], "qwen4");
        let served = ResolvedModel {
            spec: spec("flash", 18090),
            provider_name: "strata".into(),
            kind: "openai".into(),
            base_url: "http://127.0.0.1:18090/v1".into(),
            api_key: None,
        };
        assert!(register(&mut a, &[], "flash").is_none(), "not served: nothing changes");
        assert!(a.router().get("qwen4").is_some());
        assert_eq!(register(&mut a, &[served], "flash").as_deref(), Some("flash"));
        assert!(a.router().get("qwen4").is_none(), "no longer served by Po's engine");
        assert!(a.router().get("mine").is_some(), "the user's own server is left alone");
    }
}
