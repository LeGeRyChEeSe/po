//! `/pack`: the model packs of this PC (see `po_agent::pack`) - listed, created, changed, picked
//! for the session like a model (`/model pack:<id>` too). A pack's models not on the PC yet
//! (chosen on Hugging Face) are downloaded once the pack is created, one after the other.

use po_agent::pack::{self, Pack, PackModel, Packs, Role};
use po_agent::{Agent, AgentEvent};
use po_i18n::t;

use crate::commands::Reply;
use crate::local_ui::LocalManager;

/// The names of the models this PC can start, and those the session already reaches (one declared in `po.toml`, a server on the network).
fn on_pc(agent: &Agent, local: &LocalManager) -> Vec<String> {
    let mut names: Vec<String> = crate::engines_ops::all_models(local, local.engines.report.as_ref()).iter().map(|m| m.name().to_owned()).collect();
    let key = crate::pack_switch::key;
    for model in agent.router().models() {
        if !names.iter().any(|n| key(n) == key(&model.id)) {
            names.push(model.id.clone());
        }
    }
    names
}

/// A model named in a command: one of the PC's (its whole name, or words of it naming one only),
/// or `hf:<owner>/<repo>/<file>` for one to download.
pub(crate) fn parse_model(token: &str, on_pc: &[String]) -> Result<PackModel, String> {
    if let Some(rest) = token.strip_prefix("hf:") {
        let mut parts = rest.splitn(3, '/');
        return match (parts.next(), parts.next(), parts.next()) {
            (Some(owner), Some(repo), Some(file)) if !owner.is_empty() && !repo.is_empty() && file.to_lowercase().ends_with(".gguf") => {
                Ok(PackModel::from_hub(format!("{owner}/{repo}"), file))
            }
            _ => Err(t!("pack.cmd.bad_hub", token = token).to_owned()),
        };
    }
    let wanted = token.to_lowercase();
    if let Some(exact) = on_pc.iter().find(|m| m.to_lowercase() == wanted) {
        return Ok(PackModel::local(exact.clone()));
    }
    let found: Vec<&String> = on_pc.iter().filter(|m| m.to_lowercase().contains(&wanted)).collect();
    match found.as_slice() {
        [one] => Ok(PackModel::local((*one).clone())),
        [] => Err(t!("pack.cmd.unknown_model", model = token).to_owned()),
        many => Err(t!("pack.cmd.ambiguous", model = token, names = many.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", ")).to_owned()),
    }
}

/// The files of the pack to download: chosen on Hugging Face, not on the PC.
pub(crate) fn to_download(pack: &Pack, on_pc: &[String]) -> Vec<(String, String)> {
    let key = crate::pack_switch::key;
    pack.models
        .iter()
        .filter(|m| !on_pc.iter().any(|p| key(p) == key(&m.id)))
        .filter_map(|m| Some((m.repo.clone()?, m.file.clone()?)))
        .collect()
}

/// Starts downloading what the pack lacks; said in the reply.
pub(crate) fn download_missing(pack: &Pack, on_pc: &[String], reply: &mut Reply) {
    let files = to_download(pack, on_pc);
    if files.is_empty() {
        return;
    }
    let names: Vec<String> = files.iter().map(|(_, f)| f.rsplit('/').next().unwrap_or(f).to_owned()).collect();
    match crate::engine_installs::start_files_download(files) {
        Ok(()) => reply.dim(t!("pack.cmd.downloading", files = names.join(", "))),
        Err(err) => reply.warn(err),
    }
}

/// What `po load` starts for `target`: a pack (`pack:<id>`) is started as a model is - its
/// default model loaded, the pack kept for the new sessions; any other model started ends that.
pub fn launch_target(target: &str) -> Result<String, String> {
    let mut prefs = po_local::prefs::LocalPrefs::load();
    if let Some(id) = target.strip_prefix(pack::PICK_PREFIX) {
        let chosen = Packs::load().get(id).cloned().ok_or_else(|| t!("pack.cmd.unknown", id = id).to_owned())?;
        prefs.active_pack = Some(chosen.id.clone());
        prefs.save().map_err(|e| e.to_string())?;
        return Ok(chosen.default);
    }
    end_active(&mut prefs);
    Ok(target.to_owned())
}

/// A model the user starts on the PC, and the pack it was started for.
pub struct Launch {
    model: Option<po_local::prefs::Launched>,
    pack: Option<String>,
}

impl Launch {
    /// What the user started last, as it is written down now.
    pub fn kept() -> Self {
        let prefs = po_local::prefs::LocalPrefs::load();
        Self { model: prefs.launched, pack: prefs.active_pack }
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_ref().map(|l| l.model.as_str())
    }

    /// Kept for the open sessions (see [`crate::follow`]) and the new ones.
    pub fn record(&self) {
        let mut prefs = po_local::prefs::LocalPrefs::load();
        prefs.launched = self.model.clone();
        prefs.active_pack = self.pack.clone();
        let _ = prefs.save();
    }
}

/// `model` is started by the user, now.
pub fn launched(model: &str) -> Launch {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let launch = Launch { model: Some(po_local::prefs::Launched { model: model.to_owned(), at }), pack: active().map(|p| p.id) };
    launch.record();
    launch
}

/// What was started is no longer in use (another model started, or all stopped).
pub fn end_active(prefs: &mut po_local::prefs::LocalPrefs) {
    let pack = prefs.active_pack.take().is_some();
    if prefs.launched.take().is_some() || pack {
        let _ = prefs.save();
    }
}

/// The pack started as a model is, when its default model is the one stopped.
pub fn stopped(model: &str) {
    let mut prefs = po_local::prefs::LocalPrefs::load();
    let key = crate::pack_switch::key;
    let ends = match prefs.active_pack.as_ref().and_then(|id| Packs::load().get(id).cloned()) {
        Some(pack) => key(&pack.default) == key(model),
        None => prefs.launched.as_ref().is_none_or(|l| key(&l.model) == key(model)),
    };
    if ends {
        end_active(&mut prefs);
    }
}

/// The pack the new sessions work with: started as a model is, and still there.
pub fn active() -> Option<Pack> {
    let id = po_local::prefs::LocalPrefs::load().active_pack?;
    Packs::load().get(&id).cloned()
}

/// Works with the pack `id` in this session, its first model started at once.
pub async fn select(agent: &mut Agent, id: &str, reply: &mut Reply) {
    let Some(chosen) = Packs::load().get(id).cloned() else {
        reply.warn(t!("pack.cmd.unknown", id = id));
        return;
    };
    agent.set_pack(Some(chosen.clone()));
    agent.router_mut().pin(None);
    reply.accent(t!("pack.cmd.selected", name = chosen.name.clone()));
    reply.dim(chosen.summary());
    // One of its models being started (from the phone, `po load`): waited for, not started twice.
    po_tui::clear_load_cancel();
    for model in &chosen.models {
        if crate::follow::wait(&model.id).await.is_err() {
            reply.dim(t!("setup.load_cancelled"));
            return;
        }
    }
    let mut events = Vec::new();
    let ready = agent.ready_pack(&mut |e| events.push(e)).await;
    if let Some(model) = ready.filter(|_| !events.iter().any(|e| matches!(e, AgentEvent::PackSwitch { .. }))) {
        reply.accent(t!("cmd.model.running", model = po_tui::model_label(&model)));
    }
    say_switches(events, reply);
}

fn say_switches(events: Vec<AgentEvent>, reply: &mut Reply) {
    for event in events {
        if let AgentEvent::Notice(text) = event {
            reply.dim(text);
        } else if let AgentEvent::PackSwitch { role, model, stage } = event {
            let line = pack::describe(role, &model, &stage);
            if matches!(stage, pack::SwitchStage::Failed { .. }) { reply.warn(line) } else { reply.dim(line) }
        }
    }
}

/// The session's pack again, after its file changed.
fn refresh(agent: &mut Agent, packs: &Packs) {
    if let Some(active) = agent.pack().map(|p| p.id.clone()) {
        agent.set_pack(packs.get(&active).cloned());
    }
}

fn show(pack: &Pack, active: bool, reply: &mut Reply) {
    let mark = if active { t!("pack.cmd.active") } else { "" };
    reply.section(format!("{} ({}){mark}", pack.name, pack.pick_id()));
    reply.field(t!("pack.cmd.models"), pack.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", "));
    reply.field(t!("pack.cmd.default_model"), &pack.default);
    reply.field(t!("pack.auto.field"), if pack.auto { t!("pack.auto.on") } else { t!("pack.auto.off") });
    let book = po_agent::reliability::load();
    for role in Role::ALL {
        let model = pack.model_for(role);
        let set = if pack.sets(role) { model.to_owned() } else { format!("{model} {}", t!("pack.cmd.by_default")) };
        // In auto mode, the model the role would go to now, when not the one set.
        let line = match pack::auto_choice(pack, role, &book, false) {
            (chosen, pack::AutoWhy::Better { score, .. }) => t!("pack.auto.now", model = chosen, score = score, set = set),
            _ => set,
        };
        reply.field(role.label(), line);
    }
}

pub async fn command(agent: &mut Agent, local: &mut LocalManager, words: &[&str], reply: &mut Reply) {
    if local.engines.report.is_none() {
        let mut engines = std::mem::take(&mut local.engines);
        crate::engines_ui::detect(local, &mut engines).await;
        local.engines = engines;
    }
    let mut packs = Packs::load();
    let active = agent.pack().map(|p| p.id.clone());
    match words {
        [] | ["list" | "liste"] => {
            if packs.packs.is_empty() {
                reply.dim(t!("pack.cmd.none"));
            }
            for pack in &packs.packs {
                let mark = if active.as_deref() == Some(pack.id.as_str()) { t!("pack.cmd.active") } else { "" };
                reply.item(format!("{}{mark}", pack.pick_id()), format!("{} - {}", pack.name, pack.summary()));
            }
            reply.dim(t!("pack.cmd.usage"));
        }
        ["show" | "voir", id] => match packs.get(id) {
            Some(pack) => show(pack, active.as_deref() == Some(pack.id.as_str()), reply),
            None => reply.warn(t!("pack.cmd.unknown", id = id)),
        },
        ["use" | "utiliser", id] => select(agent, id, reply).await,
        ["off" | "aucun" | "none"] => {
            agent.set_pack(None);
            reply.accent(t!("pack.cmd.off"));
        }
        ["new" | "nouveau" | "create", name, models @ ..] => {
            let on_pc = on_pc(agent, local);
            let mut chosen = Vec::new();
            for token in models {
                match parse_model(token, &on_pc) {
                    Ok(model) => chosen.push(model),
                    Err(err) => {
                        reply.warn(err);
                        return;
                    }
                }
            }
            let created = Pack::new(name, chosen);
            match packs.upsert(created) {
                Ok(id) => {
                    if let Err(err) = packs.save() {
                        reply.warn(err);
                        return;
                    }
                    let saved = packs.get(&id).cloned().unwrap_or_else(|| unreachable!("just saved"));
                    reply.accent(t!("pack.cmd.created", name = saved.name.clone(), id = saved.pick_id()));
                    reply.dim(saved.summary());
                    reply.dim(t!("pack.cmd.next", id = id));
                    download_missing(&saved, &on_pc, reply);
                }
                Err(err) => reply.warn(err.to_string()),
            }
        }
        ["default" | "defaut" | "défaut", id, model] => edit(agent, &mut packs, id, reply, |pack| {
            let found = pack.models.iter().find(|m| m.id.to_lowercase().contains(&model.to_lowercase())).map(|m| m.id.clone());
            match found {
                Some(m) => {
                    pack.default = m;
                    Ok(())
                }
                None => Err(t!("pack.cmd.not_in_pack", model = *model).to_owned()),
            }
        }),
        ["role", id, role, model] => {
            let Some(role) = Role::parse(role) else {
                reply.warn(t!("pack.cmd.unknown_role", role = *role, roles = Role::ALL.map(|r| r.key()).join(", ")));
                return;
            };
            edit(agent, &mut packs, id, reply, |pack| {
                if matches!(*model, "default" | "defaut" | "défaut") {
                    pack.roles.remove(&role);
                    return Ok(());
                }
                let found = pack.models.iter().find(|m| m.id.to_lowercase().contains(&model.to_lowercase())).map(|m| m.id.clone());
                match found {
                    Some(m) => {
                        pack.roles.insert(role, m);
                        Ok(())
                    }
                    None => Err(t!("pack.cmd.not_in_pack", model = *model).to_owned()),
                }
            });
        }
        ["auto", id, switch] => {
            let on = match switch.to_lowercase().as_str() {
                "on" | "oui" | "yes" | "1" | "true" => true,
                "off" | "non" | "no" | "0" | "false" => false,
                _ => {
                    reply.warn(t!("pack.auto.bad_switch"));
                    return;
                }
            };
            edit(agent, &mut packs, id, reply, |pack| {
                pack.auto = on;
                Ok(())
            });
        }
        ["add" | "ajouter", id, model] => {
            let on_pc = on_pc(agent, local);
            match parse_model(model, &on_pc) {
                Ok(new) => {
                    edit(agent, &mut packs, id, reply, |pack| {
                        pack.models.push(new);
                        Ok(())
                    });
                    if let Some(pack) = packs.get(id) {
                        download_missing(pack, &on_pc, reply);
                    }
                }
                Err(err) => reply.warn(err),
            }
        }
        ["drop" | "retirer", id, model] => edit(agent, &mut packs, id, reply, |pack| {
            let found = pack.models.iter().find(|m| m.id.to_lowercase().contains(&model.to_lowercase())).map(|m| m.id.clone());
            match found {
                Some(m) => {
                    pack.remove_model(&m);
                    Ok(())
                }
                None => Err(t!("pack.cmd.not_in_pack", model = *model).to_owned()),
            }
        }),
        ["rename" | "renommer", id, name @ ..] if !name.is_empty() => edit(agent, &mut packs, id, reply, |pack| {
            pack.name = name.join(" ");
            Ok(())
        }),
        ["rm" | "remove" | "supprimer", id] => match packs.remove(id) {
            Some(gone) => {
                if let Err(err) = packs.save() {
                    reply.warn(err);
                    return;
                }
                if active.as_deref() == Some(gone.id.as_str()) {
                    agent.set_pack(None);
                }
                reply.accent(t!("pack.cmd.removed", name = gone.name));
            }
            None => reply.warn(t!("pack.cmd.unknown", id = id)),
        },
        _ => reply.warn(t!("pack.cmd.usage")),
    }
}

/// Changes the pack `id`, saved once still valid; the session's pack follows.
fn edit(agent: &mut Agent, packs: &mut Packs, id: &str, reply: &mut Reply, change: impl FnOnce(&mut Pack) -> Result<(), String>) {
    let Some(mut pack) = packs.get(id).cloned() else {
        reply.warn(t!("pack.cmd.unknown", id = id));
        return;
    };
    if let Err(err) = change(&mut pack) {
        reply.warn(err);
        return;
    }
    match packs.upsert(pack) {
        Ok(id) => {
            if let Err(err) = packs.save() {
                reply.warn(err);
                return;
            }
            refresh(agent, packs);
            if let Some(pack) = packs.get(&id) {
                reply.accent(t!("pack.cmd.changed", name = pack.name.clone()));
                reply.dim(pack.summary());
            }
        }
        Err(err) => reply.warn(err.to_string()),
    }
}

// ---- The phone (service) ----

/// The names of the models the PC can start, from the catalog the phone reads.
async fn catalog_names() -> Vec<String> {
    crate::model_catalog::choices().await.into_iter().map(|c| c.id).collect()
}

pub(crate) fn to_info(pack: &Pack, on_pc: &[String]) -> po_wire::PackInfo {
    let key = crate::pack_switch::key;
    po_wire::PackInfo {
        id: pack.id.clone(),
        name: pack.name.clone(),
        models: pack
            .models
            .iter()
            .map(|m| po_wire::PackModelInfo {
                id: m.id.clone(),
                repo: m.repo.clone(),
                file: m.file.clone(),
                on_pc: on_pc.iter().any(|p| key(p) == key(&m.id)),
            })
            .collect(),
        default: pack.default.clone(),
        roles: Role::ALL
            .into_iter()
            .filter(|r| pack.sets(*r))
            .map(|r| po_wire::PackRoleInfo { role: r.key().to_owned(), model: pack.model_for(r).to_owned() })
            .collect(),
        auto: pack.auto,
        auto_picks: auto_picks(pack),
    }
}

/// The roles auto mode gives another model than the one set, as things stand.
fn auto_picks(pack: &Pack) -> Vec<po_wire::PackAutoPick> {
    if !pack.auto {
        return Vec::new();
    }
    let book = po_agent::reliability::load();
    Role::ALL
        .into_iter()
        .filter_map(|role| match pack::auto_choice(pack, role, &book, false) {
            (model, pack::AutoWhy::Better { score, .. }) => Some(po_wire::PackAutoPick { role: role.key().to_owned(), model, score: u32::from(score) }),
            _ => None,
        })
        .collect()
}

pub(crate) fn from_info(info: po_wire::PackInfo) -> Result<Pack, String> {
    let mut roles = std::collections::BTreeMap::new();
    for given in info.roles {
        let role = Role::parse(&given.role).ok_or_else(|| t!("pack.cmd.unknown_role", role = given.role.clone(), roles = Role::ALL.map(|r| r.key()).join(", ")))?;
        roles.insert(role, given.model);
    }
    let models = info
        .models
        .into_iter()
        .map(|m| match (m.repo, m.file) {
            (Some(repo), Some(file)) if !repo.is_empty() && !file.is_empty() => PackModel { id: m.id, repo: Some(repo), file: Some(file) },
            _ => PackModel::local(m.id),
        })
        .collect();
    Ok(Pack { id: info.id, name: info.name, models, default: info.default, roles, auto: info.auto })
}

/// Every pack, as the phone shows them.
pub async fn infos() -> (Vec<po_wire::PackInfo>, Vec<String>) {
    let on_pc = catalog_names().await;
    let packs = Packs::load();
    // A model a pack still lacks is downloaded once the one downloading before is done: a pack
    // saved during another download is not left waiting for ever.
    let missing: Vec<(String, String)> = packs.packs.iter().flat_map(|p| to_download(p, &on_pc)).collect();
    if !missing.is_empty() {
        let _ = crate::engine_installs::start_files_download(missing);
    }
    (packs.packs.iter().map(|p| to_info(p, &on_pc)).collect(), Role::ALL.iter().map(|r| r.key().to_owned()).collect())
}

/// Saves a pack from the phone; what it lacks is downloaded. Its identifier.
pub async fn save(info: po_wire::PackInfo) -> Result<String, String> {
    let pack = from_info(info)?;
    let mut packs = Packs::load();
    let id = packs.upsert(pack).map_err(|e| e.to_string())?;
    packs.save()?;
    if let Some(saved) = packs.get(&id) {
        let files = to_download(saved, &catalog_names().await);
        // Busy with another download: the pack is saved all the same, and what it lacks is
        // downloaded at a later listing (see `infos`).
        if !files.is_empty() {
            let _ = crate::engine_installs::start_files_download(files);
        }
    }
    Ok(id)
}

pub fn remove(id: &str) -> Result<String, String> {
    let mut packs = Packs::load();
    let gone = packs.remove(id).ok_or_else(|| t!("pack.cmd.unknown", id = id).to_owned())?;
    packs.save()?;
    Ok(t!("pack.cmd.removed", name = gone.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_goes_to_the_phone_and_back_unchanged() {
        let mut pack = Pack::new("p", vec![PackModel::local("a"), PackModel::from_hub("o/r", "b.gguf")]);
        pack.id = "p".into();
        pack.roles.insert(Role::Review, "b".into());
        pack.auto = true;
        let info = to_info(&pack, &["A".to_owned()]);
        assert!(info.auto);
        assert!(info.models[0].on_pc && !info.models[1].on_pc);
        assert_eq!(info.roles, vec![po_wire::PackRoleInfo { role: "review".into(), model: "b".into() }]);
        assert_eq!(from_info(info).unwrap(), pack);
        let bad = po_wire::PackInfo { roles: vec![po_wire::PackRoleInfo { role: "dance".into(), model: "a".into() }], ..Default::default() };
        assert!(from_info(bad).is_err());
    }

    #[test]
    fn a_pack_started_as_a_model_is_kept_until_another_starts_or_its_model_stops() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests that touch Po's settings env vars hold PREFS_ENV.
        unsafe {
            std::env::set_var("PO_LOCAL_PREFS", dir.path().join("local.json"));
            std::env::set_var("PO_PACKS_FILE", dir.path().join("packs.json"));
        }
        let mut packs = Packs::load();
        let mut duo = Pack::new("Duo", vec![PackModel::local("first-model"), PackModel::local("second-model")]);
        duo.roles.insert(Role::Review, "second-model".into());
        let id = packs.upsert(duo).unwrap();
        packs.save().unwrap();

        assert_eq!(launch_target(&format!("pack:{id}")).unwrap(), "first-model", "its default model is what loads");
        assert_eq!(active().map(|p| p.id), Some(id.clone()), "kept for the new sessions");
        stopped("second-model");
        assert!(active().is_some(), "another of its models stopped: still in use");
        stopped("first-model");
        assert!(active().is_none(), "its default model stopped: no longer");

        launch_target(&format!("pack:{id}")).unwrap();
        let launch = launched("first-model");
        let started = || po_local::prefs::LocalPrefs::load().launched.map(|l| l.model);
        assert_eq!((started().as_deref(), active().map(|p| p.id)), (Some("first-model"), Some(id.clone())), "what the open sessions follow");
        end_active(&mut po_local::prefs::LocalPrefs::load());
        assert!(started().is_none() && active().is_none(), "all stopped");
        launch.record();
        assert!(started().is_some() && active().is_some(), "said again once the others are stopped");
        assert_eq!(launch_target("other-model").unwrap(), "other-model");
        assert!(active().is_none(), "another model started: no longer");
        assert!(launch_target("pack:nothing").is_err());
        // SAFETY: as above.
        unsafe {
            std::env::remove_var("PO_LOCAL_PREFS");
            std::env::remove_var("PO_PACKS_FILE");
        }
    }

    #[test]
    fn a_model_is_named_by_its_name_by_words_of_it_or_on_the_hub() {
        let on_pc = vec!["qwen3.8-flash-next-iq3_xxs".to_owned(), "qwen4-35b-a3b-compact".to_owned(), "Qwen3.5-9B-Q4_K_M".to_owned()];
        assert_eq!(parse_model("qwen4", &on_pc).unwrap().id, "qwen4-35b-a3b-compact");
        assert_eq!(parse_model("QWEN3.5-9B-Q4_K_M", &on_pc).unwrap().id, "Qwen3.5-9B-Q4_K_M");
        assert!(parse_model("qwen3", &on_pc).unwrap_err().contains("qwen3.8"), "several: named");
        assert!(parse_model("llama", &on_pc).is_err());
        let hub = parse_model("hf:unsloth/Qwen3.5-4B-GGUF/Qwen3.5-4B-Q4_K_M.gguf", &on_pc).unwrap();
        assert_eq!((hub.id.as_str(), hub.repo.as_deref()), ("Qwen3.5-4B-Q4_K_M", Some("unsloth/Qwen3.5-4B-GGUF")));
        assert!(parse_model("hf:unsloth/x", &on_pc).is_err());
    }

    #[test]
    fn only_the_hub_models_not_on_the_pc_are_downloaded() {
        let on_pc = vec!["Qwen3.5-4B-Q4_K_M".to_owned(), "qwen4-35b-a3b-compact".to_owned()];
        let pack = Pack::new(
            "p",
            vec![
                PackModel::local("qwen4-35b-a3b-compact"),
                PackModel::from_hub("unsloth/Qwen3.5-4B-GGUF", "Qwen3.5-4B-Q4_K_M.gguf"),
                PackModel::from_hub("unsloth/Qwen3.5-9B-GGUF", "Qwen3.5-9B-Q4_K_M.gguf"),
            ],
        );
        assert_eq!(to_download(&pack, &on_pc), vec![("unsloth/Qwen3.5-9B-GGUF".to_owned(), "Qwen3.5-9B-Q4_K_M.gguf".to_owned())]);
    }
}
