//! Model packs: several models chosen together, each doing what it does best. A pack names its
//! models (two at least), the one used when nothing else is said (the default, started first),
//! and for each role - planning, building, reviewing, exploring, testing, summarizing - the model
//! that takes it (the default when none is set).
//!
//! In a session, the pack is picked like a model. Po then gives each piece of work to its role's
//! model: the turns themselves (planning in plan mode, building otherwise) and the subagents by
//! what they do. A model that is not served yet is started by the host ([`Switcher`]): beside the
//! others when the cards hold both without spilling into the PC's memory, in their place
//! otherwise - said in the session as it happens, never as an error.
//!
//! In auto mode, a pack's roles are given by how its models did (see [`crate::reliability`]):
//! a role goes to the pack's model with the best score in it once that score is sure enough and
//! clearly above the one of the model set for it; until then the model set keeps it. Now and
//! then a subagent's task goes to a model of the pack little seen in its role, so that the
//! ranking does not freeze on the first model tried. The choice is never a model's: only the
//! figures Po kept, the user's replay votes among them.
//!
//! The packs are kept in `packs.json` in Po's configuration folder (`PO_PACKS_FILE` for tests).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use po_core::ModelSpec;
use po_provider::Provider;
use serde::{Deserialize, Serialize};

/// What a model of a pack can be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The turns in plan mode, and the `planner` subagent.
    Plan,
    /// The turns in every other mode (the model writes the code), and the `builder` subagent.
    Build,
    /// The review of a turn's changes, and the `reviewer` subagent.
    Review,
    /// Finding and reading what a task needs: the `explorer` subagent.
    Explore,
    /// Running and writing checks: the `verifier` and `test-runner` subagents.
    Test,
    /// Condensing what was gathered: the `summarizer` subagent.
    Summarize,
}

impl Role {
    pub const ALL: [Role; 6] = [Role::Plan, Role::Build, Role::Review, Role::Explore, Role::Test, Role::Summarize];

    /// Its name in files, commands and the phone.
    pub fn key(self) -> &'static str {
        match self {
            Role::Plan => "plan",
            Role::Build => "build",
            Role::Review => "review",
            Role::Explore => "explore",
            Role::Test => "test",
            Role::Summarize => "summarize",
        }
    }

    pub fn parse(text: &str) -> Option<Role> {
        let text = text.trim().to_lowercase();
        Role::ALL.into_iter().find(|r| r.key() == text).or(match text.as_str() {
            "planner" | "planif" | "planification" => Some(Role::Plan),
            "builder" | "code" | "coder" => Some(Role::Build),
            "reviewer" | "revue" | "relecture" => Some(Role::Review),
            "explorer" | "search" | "recherche" => Some(Role::Explore),
            "tests" | "verifier" | "test-runner" => Some(Role::Test),
            "summary" | "summarizer" | "resume" | "résumé" => Some(Role::Summarize),
            _ => None,
        })
    }

    /// Its name for the user, in their language.
    pub fn label(self) -> &'static str {
        match self {
            Role::Plan => po_i18n::t!("pack.role.plan"),
            Role::Build => po_i18n::t!("pack.role.build"),
            Role::Review => po_i18n::t!("pack.role.review"),
            Role::Explore => po_i18n::t!("pack.role.explore"),
            Role::Test => po_i18n::t!("pack.role.test"),
            Role::Summarize => po_i18n::t!("pack.role.summarize"),
        }
    }

    /// The role of a turn of the session itself.
    pub fn of_turn(plan_mode: bool) -> Role {
        if plan_mode { Role::Plan } else { Role::Build }
    }

    /// The role of a subagent: by its name for Po's own, by what it may do for the others.
    pub fn of_subagent(name: &str, class: po_router::TaskClass) -> Role {
        use po_router::TaskClass;
        match name {
            "planner" => Role::Plan,
            "builder" => Role::Build,
            "reviewer" => Role::Review,
            "explorer" => Role::Explore,
            "verifier" | "test-runner" => Role::Test,
            "summarizer" => Role::Summarize,
            _ => match class {
                TaskClass::Edit => Role::Build,
                TaskClass::Search => Role::Explore,
                TaskClass::Test => Role::Test,
                TaskClass::Summarize => Role::Summarize,
                TaskClass::Orchestration => Role::Plan,
                TaskClass::Classify | TaskClass::Review => Role::Review,
            },
        }
    }
}

/// A model of a pack: its name on this PC (a llama.cpp file's name without `.gguf`, a Strata
/// model's name), and where to download it from when it is not on the PC yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackModel {
    pub id: String,
    /// The Hugging Face repository and file it comes from, when it was chosen there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

impl PackModel {
    pub fn local(id: impl Into<String>) -> Self {
        Self { id: id.into(), repo: None, file: None }
    }

    /// One to download: its name on the PC will be the file's, without `.gguf` (the first part's
    /// for a split model).
    pub fn from_hub(repo: impl Into<String>, file: impl Into<String>) -> Self {
        let file = file.into();
        let name = file.rsplit('/').next().unwrap_or(&file);
        let id = name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF")).unwrap_or(name).to_owned();
        Self { id, repo: Some(repo.into()), file: Some(file) }
    }
}

/// Several models chosen together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub models: Vec<PackModel>,
    /// The model for anything no role names, started first.
    pub default: String,
    /// The model of each role set; a role absent takes the default.
    #[serde(default)]
    pub roles: BTreeMap<Role, String>,
    /// Each role given to the pack's model that did best in it (see [`auto_choice`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

/// Why a pack is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError {
    NoName,
    TooFewModels,
    SameModelTwice(String),
    DefaultNotInPack(String),
    RoleNotInPack(Role, String),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::NoName => f.write_str(po_i18n::t!("pack.error.no_name")),
            PackError::TooFewModels => f.write_str(po_i18n::t!("pack.error.too_few")),
            PackError::SameModelTwice(m) => f.write_str(&po_i18n::t!("pack.error.twice", model = m)),
            PackError::DefaultNotInPack(m) => f.write_str(&po_i18n::t!("pack.error.default_outside", model = m)),
            PackError::RoleNotInPack(r, m) => f.write_str(&po_i18n::t!("pack.error.role_outside", role = r.label(), model = m)),
        }
    }
}

/// The prefix of a pack among the models a session can pick.
pub const PICK_PREFIX: &str = "pack:";

impl Pack {
    /// A new pack of these models, the first one by default, no role set yet.
    pub fn new(name: &str, models: Vec<PackModel>) -> Self {
        let default = models.first().map(|m| m.id.clone()).unwrap_or_default();
        Self { id: String::new(), name: name.trim().to_owned(), models, default, roles: BTreeMap::new(), auto: false }
    }

    /// The model that does `role`.
    pub fn model_for(&self, role: Role) -> &str {
        self.roles.get(&role).map_or(self.default.as_str(), String::as_str)
    }

    /// Whether `role` has a model of its own (not the default).
    pub fn sets(&self, role: Role) -> bool {
        self.roles.get(&role).is_some_and(|m| *m != self.default)
    }

    pub fn holds(&self, model: &str) -> bool {
        self.models.iter().any(|m| m.id == model)
    }

    /// How the session names it among its models.
    pub fn pick_id(&self) -> String {
        format!("{PICK_PREFIX}{}", self.id)
    }

    pub fn validate(&self) -> Result<(), PackError> {
        if self.name.trim().is_empty() {
            return Err(PackError::NoName);
        }
        if self.models.len() < 2 {
            return Err(PackError::TooFewModels);
        }
        for (i, model) in self.models.iter().enumerate() {
            if self.models[..i].iter().any(|m| m.id.eq_ignore_ascii_case(&model.id)) {
                return Err(PackError::SameModelTwice(model.id.clone()));
            }
        }
        if !self.holds(&self.default) {
            return Err(PackError::DefaultNotInPack(self.default.clone()));
        }
        for (role, model) in &self.roles {
            if !self.holds(model) {
                return Err(PackError::RoleNotInPack(*role, model.clone()));
            }
        }
        Ok(())
    }

    /// Who does what, in a line: `default · build: x · review: y`.
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} {}", po_i18n::t!("pack.default"), self.default)];
        if self.auto {
            parts.insert(0, po_i18n::t!("pack.auto.tag").to_owned());
        }
        for role in Role::ALL {
            if self.sets(role) {
                parts.push(po_i18n::t!("pack.summary.role", role = role.label(), model = self.model_for(role)));
            }
        }
        parts.join(" · ")
    }

    /// A model taken out of the pack: the roles it had go back to the default; the default, if it
    /// was this one, becomes the first model left.
    pub fn remove_model(&mut self, model: &str) {
        self.models.retain(|m| m.id != model);
        self.roles.retain(|_, m| m != model);
        if self.default == model {
            self.default = self.models.first().map(|m| m.id.clone()).unwrap_or_default();
            self.roles.retain(|_, m| *m != self.default);
        }
    }
}

/// The packs on this PC.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Packs {
    #[serde(default)]
    pub packs: Vec<Pack>,
}

fn file() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PO_PACKS_FILE").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("po").join("packs.json"))
}

impl Packs {
    pub fn load() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = file().ok_or("no configuration folder")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Written aside then swapped in: a crash mid-write keeps the packs there were.
        let fresh = path.with_extension("json.new");
        std::fs::write(&fresh, text).map_err(|e| e.to_string())?;
        std::fs::rename(&fresh, &path).map_err(|e| e.to_string())
    }

    pub fn get(&self, id: &str) -> Option<&Pack> {
        let id = id.strip_prefix(PICK_PREFIX).unwrap_or(id);
        self.packs.iter().find(|p| p.id == id)
    }

    /// Adds `pack` (a new one gets an identifier from its name) or replaces the one of its
    /// identifier, once it is valid. Returns its identifier.
    pub fn upsert(&mut self, mut pack: Pack) -> Result<String, PackError> {
        pack.validate()?;
        // A role given the default model is no role of its own.
        let default = pack.default.clone();
        pack.roles.retain(|_, m| *m != default);
        if pack.id.is_empty() {
            pack.id = self.fresh_id(&pack.name);
        }
        let id = pack.id.clone();
        match self.packs.iter_mut().find(|p| p.id == id) {
            Some(existing) => *existing = pack,
            None => self.packs.push(pack),
        }
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) -> Option<Pack> {
        let id = id.strip_prefix(PICK_PREFIX).unwrap_or(id);
        let index = self.packs.iter().position(|p| p.id == id)?;
        Some(self.packs.remove(index))
    }

    /// An identifier from a name: lowercase letters, digits and dashes, unique here.
    fn fresh_id(&self, name: &str) -> String {
        let mut base: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        base.truncate(32);
        if base.is_empty() {
            base = "pack".into();
        }
        let mut id = base.clone();
        let mut n = 2;
        while self.packs.iter().any(|p| p.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
}

/// A role goes to another model in auto mode only past this many points above the model set for
/// it: two models about as good do not take turns, each switch costing a load.
pub const AUTO_MARGIN: u8 = 5;

/// One subagent's task in this many, per role, goes to a model of the pack little seen in it.
pub const EXPLORE_EVERY: u32 = 8;

/// Why auto mode gave a role to a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoWhy {
    /// The model set for the role: no other is sure enough and clearly better.
    Set,
    /// It did clearly better than the model set (`set`: that one's score, if it has one).
    Better { score: u8, set: Option<u8> },
    /// Tried: little seen in this role yet.
    Explore,
}

/// The model auto mode gives `role` in `pack`, and why: the model set for it, unless another of
/// the pack is sure enough (seen some at least) and [`AUTO_MARGIN`] points above it. With
/// `explore`, the pack's model least seen in the role (not seen enough to be sure) instead, when
/// there is one. Without auto mode, the model set.
pub fn auto_choice(pack: &Pack, role: Role, book: &crate::reliability::Book, explore: bool) -> (String, AutoWhy) {
    use crate::reliability::{self, Confidence};
    let set = pack.model_for(role).to_owned();
    if !pack.auto {
        return (set, AutoWhy::Set);
    }
    let scored = |model: &str| {
        book.get(&reliability::model_key(model)).and_then(|m| m.roles.get(role.key())).map(|t| (t.runs, reliability::score(t)))
    };
    if explore {
        let little_seen = pack
            .models
            .iter()
            .filter(|m| m.id != set)
            .map(|m| (m, scored(&m.id)))
            .filter(|(_, seen)| !matches!(seen, Some((_, Some(s)))if s.confidence > Confidence::Low))
            .min_by_key(|(m, seen)| (seen.as_ref().map_or(0, |(runs, _)| *runs), m.id.clone()));
        if let Some((model, _)) = little_seen {
            return (model.id.clone(), AutoWhy::Explore);
        }
    }
    let set_score = scored(&set).and_then(|(_, s)| s).filter(|s| s.confidence > Confidence::Low).map(|s| s.value);
    let best = pack
        .models
        .iter()
        .filter(|m| m.id != set)
        .filter_map(|m| Some((m.id.clone(), scored(&m.id)?.1?)))
        .filter(|(_, s)| s.confidence > Confidence::Low)
        .max_by(|a, b| a.1.value.cmp(&b.1.value).then(a.1.confidence.cmp(&b.1.confidence)).then(b.0.cmp(&a.0)));
    match best {
        Some((model, score)) if score.value > set_score.unwrap_or(0).saturating_add(AUTO_MARGIN) => {
            (model, AutoWhy::Better { score: score.value, set: set_score })
        }
        _ => (set, AutoWhy::Set),
    }
}

/// What auto mode chose, in a line for the session.
pub fn describe_auto(role: Role, model: &str, why: &AutoWhy, set: &str) -> String {
    let role = role.label();
    match why {
        AutoWhy::Set => po_i18n::t!("pack.auto.set", role = role, model = model),
        AutoWhy::Better { score, set: Some(other) } => {
            po_i18n::t!("pack.auto.better", role = role, model = model, score = score, set = set, other = other)
        }
        AutoWhy::Better { score, set: None } => po_i18n::t!("pack.auto.better_unseen", role = role, model = model, score = score, set = set),
        AutoWhy::Explore => po_i18n::t!("pack.auto.explore", role = role, model = model),
    }
}

/// How a model was made ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchHow {
    /// It was served already.
    Already,
    /// Started with nothing else loaded.
    Fresh,
    /// Started beside the models loaded, which keep running.
    Beside,
    /// Started in their place: they were stopped first.
    Replaced,
}

/// A model made ready by the host.
pub struct Switched {
    /// Its name in the session's router.
    pub id: String,
    /// Models the session did not know, now served (the one asked for among them).
    pub added: Vec<(ModelSpec, Arc<dyn Provider>)>,
    /// Models of the session no longer served (stopped to make room).
    pub gone: Vec<String>,
    pub how: SwitchHow,
}

/// Starts the models of a pack, for the agent: the host knows the engines.
#[async_trait]
pub trait Switcher: Send + Sync {
    /// Makes `model` (its name on this PC) served: already, beside the models loaded when the
    /// cards hold it without spilling into the PC's memory, or in their place.
    async fn ready(&self, model: &str) -> Result<Switched, String>;

    /// What [`ready`](Self::ready) would do, without starting anything.
    async fn how(&self, model: &str) -> SwitchHow;

    /// Those of `models` that run now, under the names given.
    async fn loaded(&self, models: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for model in models {
            if self.how(model).await == SwitchHow::Already {
                out.push(model.clone());
            }
        }
        out
    }

    /// The models it can start, by name: those a task can be replayed with (see `replay`).
    async fn choices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Where a pack's switch stands, for the interfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchStage {
    /// Being started: alone, beside the models loaded, or in their place.
    Loading { how: SwitchHow },
    /// Ready, after `seconds` of loading.
    Ready { seconds: u64 },
    /// It could not be started: the work goes on with `instead`.
    Failed { reason: String, instead: String },
}

/// A switch as the interfaces say it, in a line.
pub fn describe(role: Role, model: &str, stage: &SwitchStage) -> String {
    let role = role.label();
    match stage {
        SwitchStage::Loading { how: SwitchHow::Beside } => po_i18n::t!("pack.switch.loading_beside", role = role, model = model),
        SwitchStage::Loading { how: SwitchHow::Replaced } => po_i18n::t!("pack.switch.loading_replace", role = role, model = model),
        SwitchStage::Loading { .. } => po_i18n::t!("pack.switch.loading_fresh", role = role, model = model),
        SwitchStage::Ready { seconds } => po_i18n::t!("pack.switch.ready", role = role, model = model, seconds = seconds),
        SwitchStage::Failed { reason, instead } => po_i18n::t!("pack.switch.failed", role = role, model = model, reason = reason, instead = instead),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> Pack {
        let mut pack = Pack::new("Code fast", vec![PackModel::local("qwen3.8-flash-next-iq3_xxs"), PackModel::local("qwen4-35b-a3b-compact")]);
        pack.roles.insert(Role::Review, "qwen4-35b-a3b-compact".into());
        pack
    }

    #[test]
    fn a_role_without_a_model_takes_the_default() {
        let pack = pack();
        assert_eq!(pack.model_for(Role::Build), "qwen3.8-flash-next-iq3_xxs");
        assert_eq!(pack.model_for(Role::Review), "qwen4-35b-a3b-compact");
        assert!(pack.sets(Role::Review) && !pack.sets(Role::Build));
        assert!(pack.summary().contains("qwen4-35b-a3b-compact"));
    }

    #[test]
    fn a_pack_needs_a_name_two_models_and_only_its_own_models_in_roles() {
        assert_eq!(pack().validate(), Ok(()));
        let mut one = pack();
        one.models.truncate(1);
        assert_eq!(one.validate(), Err(PackError::TooFewModels));
        let mut nameless = pack();
        nameless.name = "  ".into();
        assert_eq!(nameless.validate(), Err(PackError::NoName));
        let mut twice = pack();
        twice.models.push(PackModel::local("QWEN4-35B-A3B-COMPACT"));
        assert!(matches!(twice.validate(), Err(PackError::SameModelTwice(_))));
        let mut outside = pack();
        outside.roles.insert(Role::Test, "other".into());
        assert_eq!(outside.validate(), Err(PackError::RoleNotInPack(Role::Test, "other".into())));
        let mut default = pack();
        default.default = "other".into();
        assert!(matches!(default.validate(), Err(PackError::DefaultNotInPack(_))));
    }

    #[test]
    fn packs_are_saved_found_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the only test of this crate touching PO_PACKS_FILE.
        unsafe { std::env::set_var("PO_PACKS_FILE", dir.path().join("packs.json")) };
        let mut packs = Packs::load();
        assert!(packs.packs.is_empty());
        let id = packs.upsert(pack()).unwrap();
        assert_eq!(id, "code-fast");
        assert_eq!(packs.upsert(pack()).unwrap(), "code-fast-2", "a second of the same name");
        let mut changed = packs.get("pack:code-fast").unwrap().clone();
        changed.roles.insert(Role::Plan, changed.default.clone());
        changed.roles.insert(Role::Explore, "qwen4-35b-a3b-compact".into());
        assert_eq!(packs.upsert(changed).unwrap(), "code-fast");
        packs.save().unwrap();
        let again = Packs::load();
        let saved = again.get("code-fast").unwrap();
        assert!(!saved.roles.contains_key(&Role::Plan), "a role given the default is no role of its own");
        assert_eq!(saved.model_for(Role::Explore), "qwen4-35b-a3b-compact");
        assert_eq!(again.packs.len(), 2);
        let mut again = again;
        assert!(again.remove("pack:code-fast-2").is_some());
        assert!(again.get("code-fast-2").is_none());
        let mut bad = pack();
        bad.models.truncate(1);
        assert!(again.upsert(bad).is_err(), "never saved invalid");
    }

    #[test]
    fn a_model_taken_out_gives_its_roles_back_to_the_default() {
        let mut pack = pack();
        pack.models.push(PackModel::local("third"));
        pack.roles.insert(Role::Test, "third".into());
        pack.remove_model("third");
        assert_eq!(pack.model_for(Role::Test), pack.default);
        pack.models.push(PackModel::local("third"));
        pack.remove_model("qwen3.8-flash-next-iq3_xxs");
        assert_eq!(pack.default, "qwen4-35b-a3b-compact");
        assert!(!pack.roles.contains_key(&Role::Review), "the new default's role is the default");
    }

    #[test]
    fn a_model_from_the_hub_is_named_as_its_file_will_be_on_the_pc() {
        let model = PackModel::from_hub("unsloth/Qwen3.5-9B-GGUF", "Qwen3.5-9B-Q4_K_M.gguf");
        assert_eq!(model.id, "Qwen3.5-9B-Q4_K_M");
        let split = PackModel::from_hub("x/y", "Q4/Big-Q4_K_M-00001-of-00002.gguf");
        assert_eq!(split.id, "Big-Q4_K_M-00001-of-00002");
    }

    #[test]
    fn auto_mode_gives_a_role_to_a_clearly_better_model_once_sure() {
        use crate::reliability::{Book, ModelBook, Tally};
        let mut pack = pack();
        pack.models.push(PackModel::local("third"));
        let tally = |runs: u64, completed: u64| Tally { runs, completed, ..Tally::default() };
        let mut book = Book::new();
        let mut add = |model: &str, t: Tally| {
            let entry = book.entry(crate::reliability::model_key(model)).or_insert_with(|| ModelBook { name: model.to_owned(), ..ModelBook::default() });
            entry.roles.insert(Role::Build.key().to_owned(), t);
        };
        add("qwen3.8-flash-next-iq3_xxs", tally(20, 12));
        add("qwen4-35b-a3b-compact", tally(20, 19));
        let set = pack.model_for(Role::Build).to_owned();
        assert_eq!(auto_choice(&pack, Role::Build, &book, false), (set.clone(), AutoWhy::Set), "not in auto mode: the model set");
        pack.auto = true;
        let (model, why) = auto_choice(&pack, Role::Build, &book, false);
        assert_eq!(model, "qwen4-35b-a3b-compact");
        assert!(matches!(why, AutoWhy::Better { set: Some(_), .. }));
        assert_eq!(auto_choice(&pack, Role::Build, &book, true), ("third".to_owned(), AutoWhy::Explore), "the model never seen is tried");
        assert_eq!(auto_choice(&pack, Role::Review, &book, false).1, AutoWhy::Set, "nothing seen in the role: the model set");

        // Barely better, or not seen enough to be sure: the model set keeps the role.
        let mut close = Book::new();
        for (model, t) in [("qwen3.8-flash-next-iq3_xxs", tally(20, 18)), ("qwen4-35b-a3b-compact", tally(20, 19)), ("third", tally(2, 2))] {
            let entry = close.entry(crate::reliability::model_key(model)).or_insert_with(|| ModelBook { name: model.to_owned(), ..ModelBook::default() });
            entry.roles.insert(Role::Build.key().to_owned(), t);
        }
        assert_eq!(auto_choice(&pack, Role::Build, &close, false), (set, AutoWhy::Set));
    }

    #[test]
    fn roles_follow_the_mode_and_the_subagent() {
        use po_router::TaskClass;
        assert_eq!(Role::of_turn(true), Role::Plan);
        assert_eq!(Role::of_turn(false), Role::Build);
        assert_eq!(Role::of_subagent("reviewer", TaskClass::Review), Role::Review);
        assert_eq!(Role::of_subagent("explorer", TaskClass::Search), Role::Explore);
        assert_eq!(Role::of_subagent("test-runner", TaskClass::Review), Role::Test);
        assert_eq!(Role::of_subagent("mine", TaskClass::Edit), Role::Build);
        assert_eq!(Role::parse("Revue"), Some(Role::Review));
        assert_eq!(Role::parse("build"), Some(Role::Build));
        assert_eq!(Role::parse("nothing"), None);
    }
}
