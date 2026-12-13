//! One engine, several sessions. Po's engines (its Strata, its llama.cpp) hold one model at a
//! time on a PC whose card fits one: a session whose model is not the one loaded used to start
//! its own over it, and the engine refused (`A model is already running`) - the user saw that
//! error instead of what was going on, and the message was lost (2026-12-11). Before a message,
//! the model loaded for another open session is now told, and the user chooses: answer with it
//! (both sessions share the engine, a request at a time), or wait for that session's turn to end
//! and load this one (the message waits meanwhile, as it waits for any load).

use std::time::Duration;

use po_agent::Agent;
use po_i18n::t;

/// The port Po starts its own llama.cpp on.
pub(crate) const PO_LLAMA_PORT: u16 = 18080;

/// The ports of the engines Po starts itself: only their models are ever replaced here, never a
/// server the user runs on their own (their Strata on 8080, Ollama, LM Studio).
pub(crate) fn po_ports() -> [u16; 2] {
    [PO_LLAMA_PORT, po_local::install::PO_STRATA_PORT]
}

/// The model loaded on one of Po's engines that another open session works with.
#[derive(Debug, Clone)]
pub struct Taken {
    pub model: po_wire::LoadedModel,
    /// That session's project, by its folder's name.
    pub project: String,
    /// It is answering (a turn running) right now.
    pub busy: bool,
    /// Where to ask it again whether it is still at work.
    url: String,
}

/// Two names of one model: the session's (`qwen3.8-flash-next-iq3_xxs`) and the engine's.
/// Spelled apart only by case and punctuation (`Qwen4 35B A3B Compact`, `qwen4-35b-a3b-compact`).
fn same_model(loaded: &po_wire::LoadedModel, name: &str) -> bool {
    let tidy = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    let name = tidy(name);
    [&loaded.id, &loaded.label].iter().map(|s| tidy(s)).any(|s| !s.is_empty() && (s == name || name.contains(&s) || s.contains(&name)))
}

/// An endpoint (`http://127.0.0.1:18090/v1`) on `port`.
fn on_port(endpoint: &str, port: u16) -> bool {
    crate::running::port_of(endpoint) == Some(port)
}

fn folder(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path).to_owned()
}

/// The other models loaded on Po's engines, not `name`.
pub async fn others_loaded(name: &str) -> Vec<po_wire::LoadedModel> {
    crate::running::loaded().await.into_iter().filter(|m| po_ports().contains(&m.port) && !same_model(m, name)).collect()
}

/// What an open session says of itself: at work, and the servers of its models.
async fn session_info(http: &reqwest::Client, url: &str) -> Option<serde_json::Value> {
    http.get(format!("{url}/info")).timeout(Duration::from_millis(1500)).send().await.ok()?.json().await.ok()
}

/// A model other than `name`, loaded on Po's engines, that another open session (not Po Labs,
/// which steps aside by itself) works with.
pub async fn taken_by_other(name: &str) -> Option<Taken> {
    let loaded = others_loaded(name).await;
    if loaded.is_empty() {
        return None;
    }
    let http = reqwest::Client::new();
    let me = std::process::id();
    for live in crate::service::live_sessions().into_iter().filter(|l| l.kind != "labs" && l.pid != me) {
        let url = live.url().to_owned();
        let Some(info) = session_info(&http, &url).await else { continue };
        let endpoints: Vec<&str> = info["endpoints"].as_array().into_iter().flatten().filter_map(|e| e.as_str()).collect();
        if let Some(model) = loaded.iter().find(|m| endpoints.iter().any(|e| on_port(e, m.port))) {
            return Some(Taken { model: model.clone(), project: folder(&live.workspace), busy: info["busy"].as_bool().unwrap_or(false), url });
        }
    }
    None
}

/// What the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// This session answers with the model already loaded.
    UseLoaded,
    /// Its own model is loaded once the other session's turn is over (at once if it rests).
    LoadMine,
    /// Nothing now: the message goes back.
    Cancel,
}

/// Asks the user; with no one to ask (no phone, no terminal answering), the loaded model is used:
/// nothing is taken from the other session behind its back.
pub async fn ask(agent: &Agent, name: &str, taken: &Taken) -> Choice {
    let loaded = po_tui::model_label(&taken.model.id);
    let mine = po_tui::model_label(name);
    let Some(asker) = agent.asker() else { return Choice::UseLoaded };
    let state = if taken.busy { t!("setup.share.busy") } else { t!("setup.share.idle") };
    let question = po_agent::question::Question {
        question: t!("setup.share.ask", loaded = loaded.clone(), project = taken.project.clone(), state = state, mine = mine.clone()).to_owned(),
        options: vec![
            po_agent::question::QuestionOption {
                label: t!("setup.share.use", model = loaded.clone()).to_owned(),
                description: t!("setup.share.use_about").to_owned(),
                preview: None,
            },
            po_agent::question::QuestionOption {
                label: if taken.busy { t!("setup.share.wait", model = mine.clone()) } else { t!("setup.share.load", model = mine.clone()) }.to_owned(),
                description: t!("setup.share.load_about", project = taken.project.clone()).to_owned(),
                preview: None,
            },
            po_agent::question::QuestionOption { label: t!("setup.share.cancel").to_owned(), description: t!("setup.share.cancel_about").to_owned(), preview: None },
        ],
    };
    match asker.ask(&question).await {
        Some(po_agent::question::Answer::Choice(0)) => Choice::UseLoaded,
        Some(po_agent::question::Answer::Choice(1)) => Choice::LoadMine,
        _ => Choice::Cancel,
    }
}

/// The session answers with the loaded model: it is taken into the router (asked of its server if
/// not known yet) and pinned for this session only - the remembered default does not change.
pub async fn use_loaded(agent: &mut Agent, model: &po_wire::LoadedModel) -> bool {
    let known = |agent: &Agent| {
        agent.router().models().iter().find(|s| matches!(&s.origin, po_core::Origin::Local { endpoint, .. } if on_port(endpoint, model.port))).map(|s| s.id.clone())
    };
    if known(agent).is_none() {
        for found in crate::config::discover_local().await.into_iter().filter(|m| on_port(&m.base_url, model.port)) {
            if agent.router().get(&found.spec.id).is_none() {
                agent.attach(found.spec.id.clone(), crate::chat::build_provider(&found));
                agent.router_mut().add_model(found.spec);
            }
        }
    }
    let Some(id) = known(agent) else { return false };
    agent.router_mut().pin(Some(id));
    true
}

/// Waits until the other session's turn is over (said as a load is, on the screen and the
/// phone). False when the user cancelled meanwhile.
pub async fn wait_until_free(name: &str, taken: &Taken) -> bool {
    let http = reqwest::Client::new();
    let mirror = po_tui::control::mirror();
    let since = std::time::Instant::now();
    let since_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let stage = t!("setup.share.waiting", project = taken.project.clone()).to_owned();
    mirror.loading(Some(po_wire::Loading { model: name.to_owned(), stage: stage.clone(), since_ms, stopping: false }));
    let free = loop {
        // A session gone, or that no longer says it works: free.
        let busy = session_info(&http, &taken.url).await.is_some_and(|info| info["busy"].as_bool().unwrap_or(false));
        if !busy {
            break true;
        }
        if po_tui::load_cancel_requested() {
            break false;
        }
        po_tui::set_progress(Some(t!("engines.progress.line", model = name, stage = stage.clone(), secs = since.elapsed().as_secs())));
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    po_tui::set_progress(None);
    mirror.loading(None);
    free
}

/// Empties the engine on `port` (one of Po's) of the models other than `name` before it starts:
/// the engine holds one, and refused to start another over it. Only what Po can unload.
pub async fn make_room(name: &str, port: u16) {
    for model in others_loaded(name).await.into_iter().filter(|m| m.unloadable && m.port == port) {
        let _ = crate::running::unload(model.port, &model.id).await;
    }
}

/// The flags Strata reads as its number of requests at once.
const SLOT_FLAGS: [&str; 3] = ["--parallel", "--batch", "--slots"];

/// The Qwen4 tiers (`.strata`): the only ones Strata answers several requests at once with.
fn takes_slots(model: &po_local::install::StrataModel) -> bool {
    let size = match model {
        po_local::install::StrataModel::Files { size, .. } => size.as_str(),
        po_local::install::StrataModel::Own(own) => own.size.as_str(),
    };
    matches!(size.to_lowercase().as_str(), "compact" | "balanced" | "ultra")
}

/// Two requests at once when two sessions or more are open (Po Labs aside, it steps aside):
/// each keeps its conversation in the engine, and neither waits for the other's answer. A
/// setting kept by hand (`--parallel N` of an optimization) wins. Its cost: the engine's DFlash2
/// drafter answers one request at a time, so another drafter (or none) runs, and a slot's memory
/// on the card (K/V as it is used, 108 MiB of state) moves some experts to the PC's memory.
pub fn with_session_slots(model: &po_local::install::StrataModel, extra: Vec<String>, sessions: usize) -> Vec<String> {
    if sessions < 2 || !takes_slots(model) || extra.iter().any(|e| SLOT_FLAGS.contains(&e.as_str())) {
        return extra;
    }
    let mut extra = extra;
    extra.extend(["--parallel".to_owned(), "2".to_owned()]);
    extra
}

/// The open sessions, Po Labs aside.
pub fn open_sessions() -> usize {
    crate::service::live_sessions().into_iter().filter(|l| l.kind != "labs").count()
}

/// The session's model is on one of Po's engines, which now serves another one (another
/// session loaded its own over it): forgotten by this session, which then goes through the
/// start of its model again - and the choice between the two, if the other still works with
/// it. Its requests used to go to a server holding another model. What to tell the user.
pub async fn forget_if_replaced(agent: &mut Agent) -> Option<String> {
    let model = agent.session_model()?;
    let po_core::Origin::Local { endpoint, .. } = &model.origin else { return None };
    let port = crate::running::port_of(endpoint).filter(|p| po_ports().contains(p))?;
    let served: Vec<po_wire::LoadedModel> = crate::running::loaded_with(std::slice::from_ref(endpoint)).await.into_iter().filter(|m| m.port == port).collect();
    // Nothing served (unloaded, a pause): its own start puts it back, as before.
    let now = served.iter().find(|m| !same_model(m, &model.id))?;
    if served.iter().any(|m| same_model(m, &model.id)) {
        return None;
    }
    agent.router_mut().remove_model(&model.id);
    if agent.router().pinned() == Some(model.id.as_str()) {
        agent.router_mut().pin(None);
    }
    Some(t!("setup.share.replaced", model = po_tui::model_label(&model.id), other = po_tui::model_label(&now.id)).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(id: &str, label: &str) -> po_wire::LoadedModel {
        po_wire::LoadedModel { id: id.into(), label: label.into(), port: 18090, ..Default::default() }
    }

    /// The engine's name and the session's are told apart only when they name another model.
    #[test]
    fn a_model_is_known_under_its_engines_name() {
        assert!(same_model(&loaded("qwen3.8-flash-next-iq3_xxs", ""), "qwen3.8-flash-next-iq3_xxs"));
        assert!(same_model(&loaded("iq3_xxs", "Qwen3.8 Flash Next"), "qwen3.8-flash-next-iq3_xxs"));
        assert!(!same_model(&loaded("compact-128k", "Qwen4 35B A3B Compact"), "qwen3.8-flash-next-iq3_xxs"));
        assert!(same_model(&loaded("compact-128k", "Qwen4 35B A3B Compact"), "qwen4-35b-a3b-compact"));
        assert!(!same_model(&loaded("", ""), "qwen3.8-flash-next-iq3_xxs"));
    }

    /// Two requests at once only for a Qwen4 tier, with two sessions open, and never over a
    /// setting kept by hand.
    #[test]
    fn two_slots_with_two_sessions_on_a_qwen4_tier() {
        let tier = |size: &str| po_local::install::StrataModel::Files { dir: "m".into(), size: size.into(), learned: None };
        let kept = vec!["--kv".to_owned(), "int8".to_owned()];
        assert_eq!(with_session_slots(&tier("compact"), kept.clone(), 2), vec!["--kv", "int8", "--parallel", "2"]);
        assert_eq!(with_session_slots(&tier("compact"), kept.clone(), 1), kept);
        assert_eq!(with_session_slots(&tier("iq3"), kept.clone(), 3), kept, "a GGUF pack answers one request");
        let own = vec!["--parallel".to_owned(), "4".to_owned()];
        assert_eq!(with_session_slots(&tier("balanced"), own.clone(), 2), own);
    }

    /// A session's servers are matched by their port, whatever the path or the host's spelling.
    #[test]
    fn an_endpoint_is_matched_by_its_port() {
        assert!(on_port("http://127.0.0.1:18090/v1", 18090));
        assert!(on_port("http://localhost:18090/v1", 18090));
        assert!(!on_port("http://127.0.0.1:18080/v1", 18090));
        assert!(!on_port("not a url", 18090));
        assert_eq!(folder(r"D:\Projects\demo\"), "demo");
    }
}
