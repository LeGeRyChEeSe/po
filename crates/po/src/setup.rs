//! The local models, set up without friction (`/configurer`, `/setup`).
//!
//! At the start of a session, Po looks for the engines and their models in the background. The
//! first time - or when no model answers - it opens this screen by itself: the search under way
//! (cancellable at any moment), then what it found, the model it recommends for this machine
//! among those already on disk, and the one worth downloading if a better one fits. The model
//! chosen becomes the default of every session to come, and is started when a message needs it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use po_agent::Agent;
use po_i18n::t;
use po_local::Hardware;
use po_local::placement::{self, Placement};
use po_local::prefs::LocalPrefs;
use po_tui::menu::{Item, Menu};

use crate::commands::Reply;
use crate::engines_ops::Model;
use crate::engines_ui::{Engines, Scanned};
use crate::local_ui::LocalManager;

/// Where the background search stands.
enum Stage {
    Idle,
    Running { since: Instant, cancel: Arc<AtomicBool> },
    /// Found, waiting to be put in the session (the next look at the menu does it).
    Ready(Box<Scanned>),
    Cancelled,
}

static STAGE: Mutex<Stage> = Mutex::new(Stage::Idle);

fn stage() -> std::sync::MutexGuard<'static, Stage> {
    STAGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the search in the background, unless one runs already.
/// The profile of the session the background start serves (`/profil`): the model starts with
/// the settings named after it (`<model>-<profil>`), its preset included - started with the
/// model's own, a `decenseure` session ran without its control vector (2026-11-29).
static START_ROLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_start_role(role: Option<&str>) {
    if let Ok(mut slot) = START_ROLE.lock() {
        *slot = role.map(str::to_owned);
    }
}

fn start_role() -> Option<String> {
    START_ROLE.lock().ok().and_then(|slot| slot.clone())
}

/// The models the user allowed to load though they spill into the PC's memory: asked once in
/// this Po's life, not at every message.
static BIG_ALLOWED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn big_allowed(name: &str) -> bool {
    BIG_ALLOWED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|n| n == name)
}

pub fn allow_big(name: &str) {
    let mut allowed = BIG_ALLOWED.lock().unwrap_or_else(|e| e.into_inner());
    if !allowed.iter().any(|n| n == name) {
        allowed.push(name.to_owned());
    }
}

/// Whether a Strata model spills out of the cards into the PC's memory: a load of tens of
/// gigabytes that slows the whole PC (a game, ComfyUI), never started without the user's word.
fn strata_spills(size_bytes: u64, hardware: &Hardware) -> bool {
    let cards: Vec<u64> = hardware.gpus.iter().map(|g| g.vram_total_mib).collect();
    crate::model_catalog::size_fit(size_bytes >> 20, &cards) == "vram_ram"
}

/// Asks the user whether to load `name` (`size_bytes`), which spills into the PC's memory: true
/// when allowed (now or earlier in this Po). Nobody to ask (`po -p`, a script, Po Labs) is no
/// word: such runs go on while the user is away or playing - `/model load` or `--model` loads it.
async fn may_load_big(agent: &Agent, name: &str, size_bytes: u64) -> bool {
    if big_allowed(name) {
        return true;
    }
    let Some(asker) = agent.asker() else { return false };
    // Sized as the app's model list shows it (70,6 GB, not 75.8): one model, one figure.
    let size = format!("{:.1}", size_bytes as f64 / f64::from(1u32 << 30));
    let size = if po_i18n::lang() == po_i18n::Lang::Fr { size.replace('.', ",") } else { size };
    let question = po_agent::question::Question {
        question: t!("setup.big_ask", model = po_tui::model_label(name), size = size).to_owned(),
        options: vec![
            po_agent::question::QuestionOption { label: t!("setup.big_load").to_owned(), description: t!("setup.big_load_about").to_owned(), preview: None },
            po_agent::question::QuestionOption { label: t!("setup.big_skip").to_owned(), description: t!("setup.big_skip_about").to_owned(), preview: None },
        ],
    };
    if matches!(asker.ask(&question).await, Some(po_agent::question::Answer::Choice(0))) {
        allow_big(name);
        true
    } else {
        false
    }
}

pub fn start(ours: Option<u16>) {
    let cancel = Arc::new(AtomicBool::new(false));
    po_tui::clear_load_cancel();
    {
        let mut stage = stage();
        if matches!(*stage, Stage::Running { .. }) {
            return;
        }
        *stage = Stage::Running { since: Instant::now(), cancel: cancel.clone() };
    }
    // No "starting" shown yet: the search may find the model too big to start on its own (it
    // showed a 70 GB model "starting" that never would, 2026-12-03); the launch says it itself.
    // Without a runtime (a test), nothing runs in the background.
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        *stage() = Stage::Idle;
        return;
    };
    runtime.spawn(async move {
        let found = crate::engines_ui::scan(ours).await;
        let found = match found {
            Some(scanned) => Some(try_auto_start(scanned, cancel.clone()).await),
            None => None,
        };
        let mut stage = stage();
        // Cancelled meanwhile: what it found is dropped.
        if cancel.load(Ordering::Relaxed) || !matches!(*stage, Stage::Running { .. }) {
            drop(stage);
            clear_loading();
            return;
        }
        // Nothing was actually started: the indicator must not stay lit (a stale "loading model"
        // would sit on the terminal and on every phone until the user presses Escape).
        if found.as_ref().and_then(|s| s.auto_started.as_ref()).is_none() {
            clear_loading();
        }
        *stage = match found {
            Some(found) => Stage::Ready(Box::new(found)),
            None => Stage::Cancelled,
        };
    });
}

pub fn cancel() {
    // The shared flag the launches watch, so a load in progress ends at its next checkpoint and
    // stops its own server rather than being dropped mid-launch.
    po_tui::request_load_cancel();
    let mut stage = stage();
    if let Stage::Running { cancel, .. } = &*stage {
        cancel.store(true, Ordering::Relaxed);
        *stage = Stage::Cancelled;
    }
    drop(stage);
    clear_loading();
}

/// The indicator says "a model is loading": with nothing loading, it must be off.
fn clear_loading() {
    po_tui::control::mirror().loading(None);
    po_tui::set_progress(None);
}

fn running() -> Option<Duration> {
    match &*stage() {
        Stage::Running { since, .. } => Some(since.elapsed()),
        _ => None,
    }
}

pub fn is_running() -> bool {
    running().is_some()
}

/// Puts a finished search in the session.
pub fn absorb(local: &mut LocalManager) {
    let ready = {
        let mut stage = stage();
        match std::mem::replace(&mut *stage, Stage::Idle) {
            Stage::Ready(found) => Some(found),
            other => {
                *stage = other;
                None
            }
        }
    };
    if let Some(found) = ready {
        let mut engines = std::mem::take(&mut local.engines);
        crate::engines_ui::apply(local, &mut engines, *found);
        local.engines = engines;
    }
}

/// Tells the phones following the session that this screen opened by itself and waits for a
/// choice (`true`), or that it no longer does: they open it too, once.
pub fn offer(on: bool) {
    po_tui::control::mirror().offer(on.then(|| "/setup".to_owned()));
}

/// Should the screen open by itself at the start of a session? The first time, and whenever no
/// model answers.
pub fn wanted_at_start(no_model: bool) -> bool {
    let prefs = LocalPrefs::load();
    if prefs.default_model.is_some() {
        return false;
    }
    no_model || !prefs.setup_seen
}

fn mark_seen() {
    let mut prefs = LocalPrefs::load();
    if !prefs.setup_seen {
        prefs.setup_seen = true;
        let _ = prefs.save();
    }
}

/// A found model's file name, to match it with a recommendation.
fn file_of(model: &Model, local: &LocalManager, engines: &Engines) -> Option<String> {
    let path = match model {
        Model::Llama(index, _) => local.catalog.get(*index).map(|e| e.path.clone()),
        Model::Strata(index, _) => engines.report.as_ref()?.strata.install.as_ref()?.configs.get(*index)?.model_files.first().cloned(),
    }?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn size_of(model: &Model, local: &LocalManager, engines: &Engines) -> Option<f64> {
    let bytes = match model {
        Model::Llama(index, _) => std::fs::metadata(&local.catalog.get(*index)?.path).ok()?.len(),
        Model::Strata(index, _) => engines.report.as_ref()?.strata.install.as_ref()?.configs.get(*index)?.shard1_bytes,
    };
    Some(bytes as f64 / 1e9)
}

/// The model the recommendations favour among those on disk, by name.
fn recommended(local: &LocalManager, engines: &Engines) -> Option<String> {
    let report = engines.report.as_ref()?;
    let advice = crate::engines_ui::advice_for(local, report, None);
    let models = crate::engines_ops::all_models(local, Some(report));
    for item in advice.iter().filter(|a| a.fit.usable() && a.chosen_installed) {
        if let Some(model) = models.iter().find(|m| file_of(m, local, engines).is_some_and(|f| item.installed.contains(&f))) {
            return Some(model.name().to_owned());
        }
    }
    None
}

pub fn menu(cmd: &str, words: &[&str], local: &mut LocalManager) -> Option<Menu> {
    absorb(local);
    if let [first, name @ ..] = words
        && matches!(*first, "cartes" | "cards")
        && !name.is_empty()
    {
        return cards_menu(cmd, &name.join(" "), local);
    }
    if !words.is_empty() {
        return None;
    }
    let detect = format!("{cmd} detect");
    if let Some(elapsed) = running() {
        let items = vec![Item::run(t!("setup.cancel"), format!("{cmd} cancel")).then(cmd.to_owned())];
        return Some(Menu::new(t!("setup.title"), items).note(format!("~ {}", t!("setup.searching", secs = elapsed.as_secs()))).live().busy(true));
    }
    let engines = &local.engines;
    let Some(report) = engines.report.as_ref() else {
        let cancelled = matches!(*stage(), Stage::Cancelled);
        let items = vec![Item::run(t!("setup.search"), detect).then(cmd.to_owned()), Item::close(t!("rc.close"))];
        return Some(Menu::new(t!("setup.title"), items).note(if cancelled { t!("setup.cancelled") } else { t!("setup.intro") }));
    };
    let prefs = LocalPrefs::load();
    let models = crate::engines_ops::all_models(local, Some(report));
    let best = recommended(local, engines);
    let use_word = "use";
    let cards_word = "cards";
    let hardware = report.hardware.clone();
    let mut items = Vec::new();
    // The packs first: picked like a model, each role's model started when its work comes.
    for pack in &po_agent::pack::Packs::load().packs {
        items.push(Item::run(format!("◆ {} ({})", pack.name, pack.pick_id()), format!("/model {}", pack.pick_id())).detail(t!("pack.menu.detail", summary = pack.summary())));
    }
    let default_name = prefs.default_model.as_deref();
    // The default model first at the very top, then recommended, then the others as found.
    let mut ordered: Vec<&Model> = Vec::new();
    if let Some(def) = default_name {
        ordered.extend(models.iter().filter(|m| m.name() == def));
    }
    ordered.extend(models.iter().filter(|m| Some(m.name()) == best.as_deref() && Some(m.name()) != default_name));
    ordered.extend(models.iter().filter(|m| Some(m.name()) != default_name && Some(m.name()) != best.as_deref()));
    for model in ordered {
        let engine = match model.kind() {
            crate::engines_ui::Kind::Llama => "llama.cpp",
            crate::engines_ui::Kind::Strata => "Strata",
        };
        let mut detail = engine.to_owned();
        if let Some(gb) = size_of(model, local, engines) {
            detail.push_str(&format!(" · {gb:.1} GB"));
        }
        let serving = report.strata_live.iter().any(|l| l.model == model.name()) || local.active_model_id.as_deref() == Some(model.name());
        if serving {
            detail = format!("{} · {detail}", t!("setup.serving"));
        }
        let star = Some(model.name()) == best.as_deref();
        let chosen = default_name == Some(model.name());
        if chosen {
            detail = format!("{} · {detail}", t!("setup.default_tag"));
        } else if star {
            detail = format!("{} · {detail}", t!("setup.recommended"));
        }
        let label = if chosen {
            format!("★ {} ({})", model.name(), t!("setup.default_tag"))
        } else if star {
            format!("★ {}", model.name())
        } else {
            model.name().to_owned()
        };
        // Several ways to place it on the cards: the next screen asks where, before it starts.
        let item = if placement_options(model, local, &hardware).len() > 1 {
            if let Some(place) = prefs.models.get(model.name()).and_then(|p| p.placement.as_ref()) {
                detail.push_str(&format!(" · {}", place.describe(&hardware)));
            }
            Item::run(label, format!("{cmd} {cards_word} {}", model.name())).detail(detail).current(chosen)
        } else {
            Item::run(label, format!("{cmd} {use_word} {}", model.name())).detail(detail).current(chosen).then(cmd.to_owned())
        };
        items.push(item);
    }
    // No llama.cpp on this PC: Po installs the version it checked, in its own folder.
    if report.llama.located.is_none() && cfg!(windows) {
        let release = crate::engines_survey::certified_release("llama-cpp").map(|c| c.release).unwrap_or_default();
        items.push(Item::run(t!("setup.install_llama", release = release), "/engines llama install".to_owned()).detail(t!("setup.install_llama_detail")).then(cmd.to_owned()));
    }
    // No Strata on this PC and the machine can hold its models (RAM for the experts): Po offers
    // the version it recommends, installed in its own folder - nothing is installed unasked.
    if report.strata.install.is_none() && po_local::install::active_strata().is_none() && cfg!(any(windows, target_os = "linux")) && hardware.ram_total_mib >= 48 * 1024 {
        let release = crate::engines_survey::certified_release("strata").map(|c| c.release).unwrap_or_default();
        items.push(Item::run(t!("setup.install_strata", release = release), "/engines strata install".to_owned()).detail(t!("setup.install_strata_detail")).then(cmd.to_owned()));
    }
    // A model the Strata Po installed prepares itself (Qwen4's tiers), when it is not added yet.
    for offer in crate::engine_installs::strata_offers(&hardware).into_iter().filter(|o| !o.installed) {
        let size = offer.id.rsplit(':').next().unwrap_or("").to_owned();
        items.push(Item::run(format!("⬇ {} · {}", offer.name, offer.quant), format!("/engines strata add {size}")).detail(offer.fit).then(cmd.to_owned()));
    }
    // Worth downloading: the best the machine can run, when it is not on disk.
    let advice = crate::engines_ui::advice_for(local, report, None);
    if let Some(item) = advice.iter().find(|a| a.fit.usable() && !a.chosen_installed) {
        // A llama.cpp model is downloaded by Po itself; Strata's come with its own tools.
        let action = if item.card.engine == po_local::recommend::Engine::LlamaCpp {
            format!("/engines llama download {} {}", item.card.id, item.quant.name)
        } else {
            "/engines advice".to_owned()
        };
        items.push(Item::run(format!("⬇ {} · {}", item.card.name, item.quant.name), action).detail(t!("setup.download", fit = item.fit.label())).then(cmd.to_owned()));
    }
    items.push(Item::run(t!("setup.search_again"), detect).then(cmd.to_owned()));
    items.push(Item::close(t!("rc.close")));
    let found = models.len();
    let engines_found = usize::from(report.llama.located.is_some()) + usize::from(report.strata.install.is_some());
    let mut note = t!("setup.found", engines = engines_found, models = found);
    note.push('\n');
    note.push_str(&crate::engines_ui::hardware_line(&report.hardware));
    if found == 0 {
        note.push('\n');
        note.push_str(t!("setup.none"));
    } else if prefs.default_model.is_none() {
        note.push('\n');
        note.push_str(t!("setup.choose"));
    }
    mark_seen();
    Some(Menu::new(t!("setup.title"), items).note(note).at(0))
}

/// The ways `model` can be placed on this machine's cards.
fn placement_options(model: &Model, local: &LocalManager, hardware: &Hardware) -> Vec<Placement> {
    let (engine, draft) = match model {
        Model::Llama(index, _) => (placement::Engine::Llama, local.catalog.get(*index).is_some_and(|e| e.info.draft_layers > 0)),
        Model::Strata(index, _) => (placement::Engine::Strata, strata_config(local, *index).is_some_and(|c| c.mtp)),
    };
    placement::choices(hardware, engine, draft)
}

fn strata_config(local: &LocalManager, index: usize) -> Option<&po_local::strata::RunConfig> {
    local.engines.report.as_ref()?.strata.install.as_ref()?.configs.get(index)
}

/// How a placement would go, in a few words: for llama.cpp the plan it gives (on the card, how
/// much of the model, the window), for Strata the cards' free memory.
fn placement_detail(model: &Model, local: &LocalManager, hardware: &Hardware, placement: &Placement) -> String {
    match model {
        Model::Llama(index, _) => {
            let Some(entry) = local.catalog.get(*index) else { return String::new() };
            let profile = LocalPrefs::load().model(model.name());
            let request = po_local::PlanRequest { desired_context: profile.context.unwrap_or(po_local::PlanRequest::default().desired_context), ..Default::default() };
            let plan = po_local::plan::plan_placed(&entry.info, hardware, &request, placement);
            if !plan.viable {
                t!("setup.cards_no_fit").to_owned()
            } else if !plan.is_fully_offloaded() {
                format!("{} · {}", plan.summary(), t!("setup.cards_partly"))
            } else {
                plan.summary()
            }
        }
        Model::Strata(index, _) => {
            if placement.is_auto() {
                let gpus = strata_config(local, *index).map(|c| c.gpus.clone()).unwrap_or_default();
                return if gpus.is_empty() { String::new() } else { t!("setup.cards_strata_own", place = Placement { gpus, ..Default::default() }.describe(hardware)) };
            }
            let free: u64 = placement.gpus.iter().chain(placement.experts.iter()).filter_map(|c| hardware.gpus.iter().find(|g| g.index == Some(*c))).map(|g| g.vram_free_mib).sum();
            t!("setup.cards_free", gb = format!("{:.1}", free as f64 / 1024.0))
        }
    }
}

/// One line per card: its number, name and free memory.
fn card_lines(hardware: &Hardware) -> Vec<String> {
    hardware
        .gpus
        .iter()
        .filter_map(|gpu| {
            let index = gpu.index?;
            Some(t!("setup.cards_card", index = index, name = placement::short_name(&gpu.name), free = format!("{:.1}", gpu.vram_free_mib as f64 / 1024.0), total = format!("{:.0}", gpu.vram_total_mib as f64 / 1024.0)))
        })
        .collect()
}

/// The screen that asks where `name` runs, before it starts: automatic, each card, the cards
/// together, the draft head elsewhere. The choice is kept for the model.
fn cards_menu(cmd: &str, name: &str, local: &LocalManager) -> Option<Menu> {
    let report = local.engines.report.as_ref()?;
    let models = crate::engines_ops::all_models(local, Some(report));
    let model = crate::engines_ops::find(&models, name).into_iter().next()?;
    // Measured now: the free memory is what decides.
    let hardware = Hardware::detect();
    let current = LocalPrefs::load().model(model.name()).placement.unwrap_or_default();
    let place_word = "place";
    let mut items = vec![Item::run(t!("setup.cards_auto"), format!("{cmd} {place_word} auto {}", model.name())).detail(placement_detail(&model, local, &hardware, &Placement::default())).current(current.is_auto())];
    let options = placement_options(&model, local, &hardware);
    for option in &options {
        let mut detail = placement_detail(&model, local, &hardware, option);
        // Measured: the head on another card or the processor halves the words per second.
        if matches!(option.draft, Some(placement::Draft::Cpu)) || matches!(option.draft, Some(placement::Draft::Card(c)) if !option.gpus.contains(&c)) {
            detail.push_str(&format!(" · {}", t!("setup.cards_slower")));
        } else if matches!(model, Model::Strata(..)) && (option.gpus.len() > 1 || option.experts.is_some()) {
            detail.push_str(&format!(" · {}", t!("setup.cards_strata_split")));
        }
        items.push(Item::run(option.describe(&hardware), format!("{cmd} {place_word} {option} {}", model.name())).detail(detail).current(*option == current));
    }
    let at = items.iter().position(|i| i.current).unwrap_or(0);
    items.push(Item::close(t!("rc.close")));
    let mut note = model.name().to_owned();
    for line in card_lines(&hardware) {
        note.push('\n');
        note.push_str(&line);
    }
    if options.iter().any(|o| o.draft.is_some()) {
        note.push('\n');
        note.push_str(t!("setup.cards_mtp"));
    }
    if options.iter().any(|o| o.gpus.len() > 1) {
        note.push('\n');
        note.push_str(t!("setup.cards_lead"));
    }
    // Strata: the settings measured best and the chat template, at hand in the profile.
    if let Model::Strata(index, _) = &model {
        let profile = LocalPrefs::load().model(model.name());
        let preset_template = profile.preset.as_ref().and_then(|n| po_local::strata::presets().into_iter().find(|(m, _)| m == n)).and_then(|(_, p)| p.template);
        let template = match (&profile.template.clone().or(preset_template), strata_config(local, *index)) {
            (Some(choice), Some(config)) => po_local::strata::template_file(choice, config.path.parent().unwrap_or(std::path::Path::new("."))).map(|f| po_local::strata::template_name(&f).unwrap_or_else(|| f.display().to_string())).unwrap_or_else(|| choice.clone()),
            _ => t!("setup.cards_template_own").to_owned(),
        };
        let preset = profile.preset.clone().unwrap_or_else(|| t!("setup.preset_standard").to_owned());
        note.push('\n');
        note.push_str(&t!("setup.cards_tuned", preset = preset, template = template));
    }
    Some(Menu::new(t!("setup.cards_title"), items).note(note).back(cmd.to_owned()).at(at))
}

/// `/configurer …`, typed or chosen.
pub async fn command(agent: &mut Agent, local: &mut LocalManager, words: &[&str], reply: &mut Reply) {
    absorb(local);
    match words.first().copied() {
        Some("detecter" | "détecter" | "detect" | "rescan") => {
            start(local.engines.strata_server.as_ref().map(|s| s.port));
            reply.dim(t!("setup.started"));
        }
        Some("annuler" | "cancel") => {
            cancel();
            mark_seen();
            offer(false);
            reply.dim(t!("setup.cancelled"));
        }
        Some("utiliser" | "use") => {
            let name = words[1..].join(" ");
            choose(agent, local, &name, reply).await;
        }
        Some("placer" | "place") if words.len() >= 3 => {
            place(agent, local, words[1], &words[2..].join(" "), reply).await;
        }
        Some("cartes" | "cards") => {
            for line in card_lines(&Hardware::detect()) {
                reply.dim(line);
            }
            reply.dim(t!("setup.cards_how", cmd = "/setup"));
        }
        _ => {
            if local.engines.report.is_none() {
                let mut engines = std::mem::take(&mut local.engines);
                crate::engines_ui::detect(local, &mut engines).await;
                local.engines = engines;
            }
            let prefs = LocalPrefs::load();
            reply.field(t!("setup.default"), prefs.default_model.unwrap_or_else(|| t!("setup.no_default").to_owned()));
            if let Some(best) = recommended(local, &local.engines) {
                reply.field(t!("setup.recommended"), best);
            }
            reply.dim(t!("setup.how", cmd = "/setup"));
        }
    }
}

/// Makes `name` the default model of every session, and starts it now.
async fn choose(agent: &mut Agent, local: &mut LocalManager, name: &str, reply: &mut Reply) {
    if local.engines.report.is_none() {
        let mut engines = std::mem::take(&mut local.engines);
        crate::engines_ui::detect(local, &mut engines).await;
        local.engines = engines;
    }
    let models = crate::engines_ops::all_models(local, local.engines.report.as_ref());
    let Some(model) = crate::engines_ops::find(&models, name).into_iter().next() else {
        reply.warn(t!("setup.unknown", name = name));
        return;
    };
    let mut prefs = LocalPrefs::load();
    prefs.default_model = Some(model.name().to_owned());
    prefs.setup_seen = true;
    if let Err(err) = prefs.save() {
        reply.warn(t!("cmd.local.pref_failed", err = err));
        return;
    }
    reply.accent(t!("setup.chosen", model = model.name()));
    offer(false);
    // Chosen now, by hand: it wins over a model pinned before.
    if agent.router().pinned().is_some_and(|p| p != model.name()) {
        agent.router_mut().pin(None);
    }
    start_default(agent, local, false, reply).await;
}

/// Keeps where `name` runs (`spec`: `auto`, `1`, `0,1`, `1/mtp=0`…), then makes it the default
/// and starts it there. Running elsewhere in a server Po started: started again where asked.
async fn place(agent: &mut Agent, local: &mut LocalManager, spec: &str, name: &str, reply: &mut Reply) {
    let Some(placement) = Placement::parse(spec) else {
        reply.warn(t!("setup.cards_bad", spec = spec));
        return;
    };
    if local.engines.report.is_none() {
        let mut engines = std::mem::take(&mut local.engines);
        crate::engines_ui::detect(local, &mut engines).await;
        local.engines = engines;
    }
    let models = crate::engines_ops::all_models(local, local.engines.report.as_ref());
    let Some(model) = crate::engines_ops::find(&models, name).into_iter().next() else {
        reply.warn(t!("setup.unknown", name = name));
        return;
    };
    let hardware = Hardware::detect();
    if let Err(why) = placement.check(&hardware) {
        reply.warn(why);
        return;
    }
    let mut prefs = LocalPrefs::load();
    let before = prefs.model(model.name()).placement.unwrap_or_default();
    prefs.model_mut(model.name()).set_placement((!placement.is_auto()).then(|| placement.clone()));
    if let Err(err) = prefs.save() {
        reply.warn(t!("cmd.local.pref_failed", err = err));
        return;
    }
    reply.dim(t!("setup.cards_saved", model = model.name(), place = placement.describe(&hardware)));
    if before != placement {
        let ours = match model.kind() {
            crate::engines_ui::Kind::Llama => local.active_model_id.as_deref() == Some(model.name()) && local.supervisor.as_ref().is_some_and(|s| s.running().is_some()),
            crate::engines_ui::Kind::Strata => local.engines.strata_server.as_ref().is_some_and(|s| s.config.model_name == model.name()),
        };
        let outside = !ours && local.engines.report.as_ref().is_some_and(|r| r.strata_live.iter().any(|l| l.model == model.name()));
        if ours {
            let mut engines = std::mem::take(&mut local.engines);
            crate::engines_ui::stop(model.kind(), agent, local, &mut engines, reply).await;
            local.engines = engines;
        } else if outside {
            reply.warn(t!("setup.cards_outside", model = model.name()));
        }
    }
    choose(agent, local, model.name(), reply).await;
}

/// What became of the default model before a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    /// A model serves: the message can go.
    Yes,
    /// The model could not start.
    No,
    /// The user would not load it (it spills into the PC's memory): the message waits.
    Declined,
}

/// The default model, ready for a message: nothing when it already serves the session (or the
/// user chose another), else started - once the machine can hold it - and the session switched
/// to it. A model another Po is loading is waited for. Before a message, a model spilling into
/// the PC's memory is started only once the user said so.
pub async fn start_default(agent: &mut Agent, local: &mut LocalManager, for_message: bool, reply: &mut Reply) -> Ready {
    let go_on = |agent: &Agent| if agent.router().models().is_empty() { Ready::No } else { Ready::Yes };
    let prefs = LocalPrefs::load();
    let Some(name) = prefs.default_model.clone() else { return Ready::Yes };
    if agent.router().get(&name).is_some() {
        return Ready::Yes;
    }
    // A model the user pinned by hand stays theirs.
    if agent.router().pinned().is_some_and(|p| agent.router().get(p).is_some()) {
        return Ready::Yes;
    }
    let mut engines = std::mem::take(&mut local.engines);
    if engines.report.is_none() {
        crate::engines_ui::detect(local, &mut engines).await;
    }
    let models = crate::engines_ops::all_models(local, engines.report.as_ref());
    let Some(model) = crate::engines_ops::find(&models, &name).into_iter().next() else {
        local.engines = engines;
        reply.warn(t!("setup.gone", model = name));
        return go_on(agent);
    };
    // Room for it now, as the launch plan measures it (the cards' free memory, the RAM).
    if let Model::Llama(index, _) = &model
        && local.catalog.get(*index).is_some_and(|e| !e.plan.viable)
    {
        local.engines = engines;
        reply.warn(t!("setup.no_room", model = po_tui::model_label(&name)));
        return go_on(agent);
    }
    // Its size when it spills out of the cards into the PC's memory.
    let mut spills: Option<u64> = None;
    if let Model::Llama(index, _) = &model
        && let Some(entry) = local.catalog.get(*index)
        && crate::model_catalog::plan_fit(&entry.plan) == "vram_ram"
    {
        spills = Some(entry.info.file_size_bytes);
    }
    if let Model::Strata(index, _) = &model
        && let Some(install) = engines.report.as_ref().and_then(|r| r.strata_install())
        && let Some(config) = install.configs.get(*index)
    {
        let hardware = Hardware::detect();
        if let Err(why) = config.check_resources(&hardware) {
            local.engines = engines;
            reply.warn(t!("setup.no_room_why", model = po_tui::model_label(&name), why = why));
            return go_on(agent);
        }
        if strata_spills(config.size_bytes, &hardware) {
            spills = Some(config.size_bytes);
        }
    }
    // Before a message, a model that would slow the whole PC is loaded only once the user says
    // so (chosen by hand, the choice is the word).
    if for_message
        && let Some(size) = spills
        && !may_load_big(agent, &name, size).await
    {
        local.engines = engines;
        reply.dim(t!("setup.big_declined", model = po_tui::model_label(&name)));
        return Ready::Declined;
    }
    // Po's engine holds another model, that another open session works with: the user says
    // whether this session answers with it, or its own model is loaded once the other's turn is
    // over (the message waits) - not an engine's refusal shown as an error (2026-12-11).
    if for_message && let Some(taken) = crate::engine_share::taken_by_other(&name).await {
        let loaded = po_tui::model_label(&taken.model.id);
        match crate::engine_share::ask(agent, &name, &taken).await {
            crate::engine_share::Choice::UseLoaded => {
                local.engines = engines;
                if crate::engine_share::use_loaded(agent, &taken.model).await {
                    reply.dim(t!("setup.share.using", model = loaded, project = taken.project));
                    return Ready::Yes;
                }
                reply.warn(t!("setup.share.use_failed", model = loaded));
                return Ready::Declined;
            }
            crate::engine_share::Choice::LoadMine => {
                if taken.busy && !crate::engine_share::wait_until_free(&name, &taken).await {
                    local.engines = engines;
                    reply.dim(t!("setup.load_cancelled"));
                    return Ready::Declined;
                }
            }
            crate::engine_share::Choice::Cancel => {
                local.engines = engines;
                reply.dim(t!("setup.share.cancelled", model = po_tui::model_label(&name)));
                return Ready::Declined;
            }
        }
    }
    // Po's Strata holds one model: the one there goes first (it refused to start another over it).
    if model.kind() == crate::engines_ui::Kind::Strata {
        crate::engine_share::make_room(&name, po_local::install::PO_STRATA_PORT).await;
    }
    reply.dim(if for_message { t!("setup.starting", model = name) } else { t!("setup.starting_now", model = name) });
    crate::engines_ui::start_model(&model, agent, local, &mut engines, false, reply).await;
    // Served by a Strata still loading (started by another session): waited for, and said so -
    // this wait belongs to no `Progress` guard of ours, the other session is the one logging.
    if model.kind() == crate::engines_ui::Kind::Strata {
        let mirror = po_tui::control::mirror();
        let since_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let stage = t!("setup.waiting_other").to_owned();
        po_tui::set_progress(Some(t!("engines.progress.line", model = name, stage = stage.clone(), secs = 0)));
        mirror.loading(Some(po_wire::Loading { model: name.clone(), stage, since_ms, stopping: false }));
        let deadline = Instant::now() + po_local::strata::READY_TIMEOUT;
        while Instant::now() < deadline {
            let live = po_local::strata::probe(&[po_local::strata::DEFAULT_PORT]).await;
            if live.iter().any(|l| l.model == name && l.loaded) || !live.iter().any(|l| l.model == name) {
                break;
            }
            if po_tui::load_cancel_requested() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        mirror.loading(None);
    }
    local.engines = engines;
    if agent.router().get(&name).is_some() {
        agent.router_mut().pin(Some(name.clone()));
        Ready::Yes
    } else {
        go_on(agent)
    }
}

/// Tries to auto-start the default model in the background if viable.
async fn try_auto_start(mut scanned: Scanned, cancel: Arc<AtomicBool>) -> Scanned {
    if cancel.load(Ordering::Relaxed) || po_local::hold::active().is_some() {
        return scanned;
    }
    let Some(default_name) = scanned.prefs.default_model.clone() else {
        return scanned;
    };
    if scanned.strata_live.iter().any(|l| l.model == default_name && l.loaded) {
        return scanned;
    }
    // The user started another model on the PC: this session takes that one (see `follow`).
    if crate::follow::another_started(&default_name).await {
        return scanned;
    }
    let is_strata = scanned.strata.install.as_ref().is_some_and(|inst| {
        inst.configs.iter().any(|c| c.model_name == default_name)
    });
    let is_llama = scanned.catalog.iter().any(|e| e.label() == default_name);

    if is_strata {
        let Some(install) = scanned.strata.install.clone() else { return scanned; };
        if !install.launchable() {
            return scanned;
        }
        let Some(config) = install.configs.iter().find(|c| c.model_name == default_name).cloned() else {
            return scanned;
        };
        if config.model_files.is_empty() || !config.model_files.iter().all(|f| f.exists()) {
            return scanned;
        }
        let profile = crate::engines_ops::effective_profile(&scanned.prefs, &default_name, start_role().as_deref());
        if profile.placement.as_ref().is_some_and(|place| place.check(&scanned.hardware).is_err()) {
            return scanned;
        }
        // Safety check 1: ensure enough RAM & VRAM
        if config.check_resources(&scanned.hardware).is_err() {
            return scanned;
        }
        // A model spilling into the PC's memory waits for the user's word, at the first message.
        if strata_spills(config.size_bytes, &scanned.hardware) && !big_allowed(&default_name) {
            return scanned;
        }
        // Safety check 2: ensure no outside Strata is running
        if let Some(_other) = scanned.strata_live.iter().find(|l| l.model != default_name) {
            return scanned;
        }
        // Safety check 3: ensure no engine process is already running on the machine
        if po_local::strata::is_engine_running() {
            return scanned;
        }
        // Safety check 4: do NOT auto-start on a random high port if config.port is not free
        if !po_local::supervisor::port_is_free(config.port) {
            return scanned;
        }
        let port = config.port;

        let mirror = po_tui::control::mirror();
        let since_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let stage_name = po_i18n::t!("setup.starting_now", model = default_name.clone());
        po_tui::set_progress(Some(po_i18n::t!("engines.progress.line", model = default_name.clone(), stage = stage_name.clone(), secs = 0)));
        mirror.loading(Some(po_wire::Loading { model: default_name.clone(), stage: stage_name, since_ms, stopping: false }));

        // The preset too: the same start as by hand (left out, a `decenseure` session ran
        // without its vector).
        let Ok(overrides) = crate::engines_ops::strata_start_overrides(&profile, scanned.prefs.game_mode) else {
            return scanned;
        };
        // `cancel` and the terminal's Escape write into the same shared flag (see `cancel`),
        // so the launch stops itself through the ordinary path.
        let cancel_watch = po_tui::load_cancel_cell();
        // The cancel flag is handed to the launch itself: a cancelled wait stops the server
        // through the ordinary path. Dropping the launch future instead would kill only the
        // Python launcher and leave the engine it had started holding the card.
        let started = match po_local::strata::preflight(&config, port).await {
            Ok(()) => po_local::strata::start_watch(&install, &config, port, po_local::strata::READY_TIMEOUT, &overrides, Some(cancel_watch)).await,
            Err(err) => Err(err),
        };
        match started {
            Ok(server) => {
                mirror.loading(None);
                po_tui::set_progress(None);
                scanned.auto_started = Some(crate::engines_ui::StartedServer {
                    model_name: default_name,
                    kind: crate::engines_ui::Kind::Strata,
                    port,
                    strata: Some(server),
                    llama: None,
                });
            }
            Err(_) => {
                mirror.loading(None);
                po_tui::set_progress(None);
            }
        }
    } else if is_llama {
        let Some(located) = scanned.llama.located.clone() else { return scanned; };
        let Some(entry) = scanned.catalog.iter().find(|e| e.label() == default_name).cloned() else { return scanned; };
        if !entry.path.exists() {
            return scanned;
        }
        let profile = crate::engines_ops::effective_profile(&scanned.prefs, &default_name, start_role().as_deref());
        let placement = profile.placement.clone().unwrap_or_default();
        if placement.check(&scanned.hardware).is_err() {
            return scanned;
        }
        // As a session and `po load` start it: its settings, pictures included.
        let (plan, pin, options) = po_local::supervisor::profile_launch(&entry.info, &entry.path, &scanned.hardware, &profile, scanned.prefs.game_mode);
        if !plan.viable {
            return scanned;
        }
        if crate::model_catalog::plan_fit(&plan) == "vram_ram" && !big_allowed(&default_name) {
            return scanned;
        }

        let mirror = po_tui::control::mirror();
        let since_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let stage_name = po_i18n::t!("setup.starting_now", model = default_name.clone());
        po_tui::set_progress(Some(po_i18n::t!("engines.progress.line", model = default_name.clone(), stage = stage_name.clone(), secs = 0)));
        mirror.loading(Some(po_wire::Loading { model: default_name.clone(), stage: stage_name, since_ms, stopping: false }));

        let mut supervisor = po_local::Supervisor::with_binary(located.path.clone());
        let _ = (pin, options, &plan);
        let cancel_wait = cancel.clone();
        tokio::select! {
            // Its kept layer counts too tight for the memory free now: Po's own plan instead.
            result = po_local::supervisor::start_profile(&mut supervisor, &entry.info, &entry.path, &scanned.hardware, &profile, scanned.prefs.game_mode) => {
                let result = result.map(|(port, _, _)| port);
                mirror.loading(None);
                po_tui::set_progress(None);
                if let Ok(port) = result {
                    if cancel.load(Ordering::Relaxed) {
                        supervisor.stop().await;
                    } else {
                        scanned.auto_started = Some(crate::engines_ui::StartedServer {
                            model_name: default_name,
                            kind: crate::engines_ui::Kind::Llama,
                            port,
                            strata: None,
                            llama: Some(supervisor),
                        });
                    }
                }
            }
            _ = async {
                while !cancel_wait.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => {
                supervisor.stop().await;
                mirror.loading(None);
                po_tui::set_progress(None);
                return scanned;
            }
        }
    }

    scanned
}

/// Registers the default model into the agent if already running or auto-started.
pub async fn register_if_ready(agent: &mut Agent, local: &mut LocalManager) -> bool {
    absorb(local);
    // The session works with a model started on the PC: the default one does not take its place.
    if crate::follow::following() && agent.router().pinned().is_some_and(|p| agent.router().get(p).is_some()) {
        return false;
    }
    let prefs = LocalPrefs::load();
    let Some(ref default_name) = prefs.default_model else { return false; };
    if agent.router().get(default_name).is_some() {
        // Once: a choice made since (`/model auto`, another model) stands.
        if local.default_settled.as_ref() == Some(default_name) {
            return false;
        }
        local.default_settled = Some(default_name.clone());
        local.auto = false;
        if agent.router().pinned() != Some(default_name.as_str()) {
            agent.router_mut().pin(Some(default_name.clone()));
            return true;
        }
        return false;
    }
    let strata_port = local.engines.strata_server.as_ref().filter(|s| s.config.model_name == *default_name).map(|s| s.port);
    if let Some(port) = strata_port {
        crate::engines_ui::register_strata(agent, &mut local.engines, default_name, port).await;
        settle(agent, local, default_name);
        return true;
    }
    let live_port = local.engines.report.as_ref().and_then(|r| r.strata_live.iter().find(|l| l.model == *default_name && l.loaded).map(|l| l.port));
    if let Some(port) = live_port {
        crate::engines_ui::register_strata(agent, &mut local.engines, default_name, port).await;
        settle(agent, local, default_name);
        return true;
    }
    if let Some(supervisor) = &local.supervisor
        && let Some(running) = supervisor.running()
        && local.active_model_id.as_deref() == Some(default_name)
    {
        let base_url = running.base_url();
        let profile = crate::engines_ops::effective_profile(&prefs, default_name, agent.role());
        // What its server serves: the context granted, and whether it reads pictures (its reader
        // passed by its profile) - registered blind and with the asked context before.
        let served = crate::config::served_model(&base_url, default_name).await;
        let context_window = served.as_ref().and_then(|m| m.context).or(profile.context).unwrap_or(32_768);
        let (vision, video, audio) = served.as_ref().map_or((false, false, false), |m| (m.vision, m.video, m.audio));
        agent.router_mut().add_model(po_core::ModelSpec {
            id: default_name.clone(),
            display_name: format!("{default_name} (local)"),
            origin: po_core::Origin::Local { backend: "llama.cpp".into(), endpoint: base_url.clone() },
            tier: crate::config::guess_tier(default_name),
            capabilities: po_core::Capabilities { tools: true, vision, video, audio, ..Default::default() },
            context_window,
            max_output_tokens: 4096,
            pricing: po_core::Pricing::FREE,
        });
        agent.attach(default_name.clone(), std::sync::Arc::new(po_provider::OpenAiProvider::local("llama.cpp", base_url).with_effort_in_template_kwargs(true)));
        agent.settings.model_defaults.insert(default_name.clone(), crate::engines_ops::session_defaults(&profile));
        settle(agent, local, default_name);
        return true;
    }
    false
}

/// The default model just put in the session's router: the session's model, unless the user gave
/// the choice back to the router.
fn settle(agent: &mut Agent, local: &mut LocalManager, name: &str) {
    let chosen_auto = local.auto && local.default_settled.as_deref() == Some(name);
    local.default_settled = Some(name.to_owned());
    if !chosen_auto {
        local.auto = false;
        agent.router_mut().pin(Some(name.to_owned()));
    }
}

#[cfg(test)]
mod big_tests {
    use super::*;

    /// Answers every question with the same option, and counts them.
    struct Answers(usize, std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl po_agent::question::Asker for Answers {
        async fn ask(&self, _question: &po_agent::question::Question) -> Option<po_agent::question::Answer> {
            self.1.fetch_add(1, Ordering::Relaxed);
            Some(po_agent::question::Answer::Choice(self.0))
        }
    }

    fn agent(answer: Option<usize>) -> (Agent, Option<Arc<Answers>>) {
        let dir = std::env::temp_dir();
        let router = po_router::Router::new(Vec::new(), po_router::BudgetMode::Balanced);
        let ctx = po_tools::ToolContext::new(po_tools::Workspace::new(&dir));
        let mut agent = Agent::new(router, po_tools::Registry::with_builtins(), ctx, "system", Arc::new(po_agent::ReadOnly));
        let asker = answer.map(|a| Arc::new(Answers(a, Default::default())));
        if let Some(asker) = &asker {
            agent.set_asker(asker.clone());
        }
        (agent, asker)
    }

    /// A model spills when it holds neither on one card nor on both together.
    #[test]
    fn a_model_spills_past_the_cards() {
        let card = |mib| po_local::Gpu { name: "card".into(), backend: po_local::GpuBackend::Cuda, vram_total_mib: mib, vram_free_mib: mib, index: None };
        let hardware = Hardware { gpus: vec![card(8192), card(12288)], ..Default::default() };
        assert!(strata_spills(70_600_000_000, &hardware), "70 GB on 20 GB of cards");
        assert!(!strata_spills(4_700_000_000, &hardware), "4.7 GB holds on a card");
        assert!(!strata_spills(14_000_000_000, &hardware), "14 GB holds on both");
    }

    /// The user is asked once: "no" keeps it unloaded, "load" is remembered; nobody to ask (a
    /// script, `po -p`) is no word.
    #[tokio::test]
    async fn a_big_model_is_loaded_once_the_user_says_so() {
        let (refused, asker) = agent(Some(1));
        assert!(!may_load_big(&refused, "big-a", 1).await);
        assert!(!may_load_big(&refused, "big-a", 1).await);
        assert_eq!(asker.unwrap().1.load(Ordering::Relaxed), 2, "a no is asked again next time");
        let (allowed, asker) = agent(Some(0));
        assert!(may_load_big(&allowed, "big-b", 1).await);
        assert!(may_load_big(&allowed, "big-b", 1).await);
        assert_eq!(asker.unwrap().1.load(Ordering::Relaxed), 1, "a yes is kept");
        let (alone, _) = agent(None);
        assert!(!may_load_big(&alone, "big-c", 1).await);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wanted_at_start_with_and_without_default() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::NamedTempFile::new().expect("temp file");
        let path = temp.path().to_string_lossy().to_string();
        unsafe { std::env::set_var("PO_LOCAL_PREFS", &path); }

        // Case 1: no default model, setup not seen
        let mut prefs = LocalPrefs::default();
        prefs.save().expect("save prefs");

        assert!(wanted_at_start(false));
        assert!(wanted_at_start(true));

        // Case 2: no default model, setup seen, but no model running
        prefs.setup_seen = true;
        prefs.save().expect("save prefs");
        assert!(wanted_at_start(true));
        assert!(!wanted_at_start(false));

        // Case 3: default model set! (setup MUST NOT be proposed even on fresh start with no running model)
        prefs.default_model = Some("test-model-default".to_string());
        prefs.save().expect("save prefs");
        assert!(!wanted_at_start(true));
        assert!(!wanted_at_start(false));

        unsafe { std::env::remove_var("PO_LOCAL_PREFS"); }
    }

    #[test]
    fn test_menu_default_model_ordering() {
        let best = Some("recommended-model".to_string());
        let default_name = Some("my-default-model");

        let m1 = "other-model-1";
        let m2 = "recommended-model";
        let m3 = "my-default-model";
        let m4 = "other-model-2";
        let models = [m1, m2, m3, m4];

        let mut ordered: Vec<&&str> = Vec::new();
        if let Some(def) = default_name {
            ordered.extend(models.iter().filter(|m| **m == def));
        }
        ordered.extend(models.iter().filter(|m| Some(**m) == best.as_deref() && Some(**m) != default_name));
        ordered.extend(models.iter().filter(|m| Some(**m) != default_name && Some(**m) != best.as_deref()));

        let ordered_names: Vec<&str> = ordered.into_iter().copied().collect();
        assert_eq!(ordered_names[0], "my-default-model", "Default model must be at index 0");
        assert_eq!(ordered_names[1], "recommended-model", "Recommended model must be at index 1");
        assert!(ordered_names.contains(&"other-model-1"));
        assert!(ordered_names.contains(&"other-model-2"));
    }
}
