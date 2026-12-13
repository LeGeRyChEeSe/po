//! `/moteurs` (`/engines`): the local model servers of the machine, for someone who does not know
//! how they work.
//!
//! Two engines for now: llama.cpp (`llama-server`) and Strata. For each one, what Po found (where,
//! which version, running or not, launched by Po or not), the models it can serve with how they
//! fit this machine, the models worth installing for this hardware, and the few actions a
//! beginner needs: start a model, stop, look in another folder, give the exact executable, add a
//! models folder, detect again.
//!
//! Detection is automatic; every choice the user makes is saved per engine in `local.json`
//! ([`po_local::prefs`]). A server Po did not start is never stopped by Po: Strata on port 8080
//! may be the user's production server, started by hand and serving someone else.

use std::sync::Arc;
use std::time::Duration;

use po_agent::Agent;
use po_core::{Capabilities, ModelSpec, Origin, Pricing};
use po_i18n::t;
use po_local::prefs::{self, LocalPrefs};
use po_local::recommend::{self, Advice, Capacity, Engine};
use po_local::{Hardware, llama, strata};
use po_provider::OpenAiProvider;
use po_tui::menu::{Item, Menu};

use crate::commands::Reply;
use crate::local_ui::LocalManager;

/// How long `llama-server --version` is given.
const VERSION_TIMEOUT: Duration = Duration::from_secs(4);

/// The two engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Llama,
    Strata,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Strata, Kind::Llama];

    pub fn parse(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "llama" | "llama.cpp" | "llamacpp" | "llama-server" | "llama-cpp" => Some(Self::Llama),
            "strata" => Some(Self::Strata),
            _ => None,
        }
    }

    /// The key of its settings in `local.json`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Llama => prefs::LLAMA_CPP,
            Self::Strata => prefs::STRATA,
        }
    }

    /// The word of the commands (`/moteurs llama …`).
    pub fn word(self) -> &'static str {
        match self {
            Self::Llama => "llama",
            Self::Strata => "strata",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Llama => "llama.cpp",
            Self::Strata => "Strata",
        }
    }

    fn engine(self) -> Engine {
        match self {
            Self::Llama => Engine::LlamaCpp,
            Self::Strata => Engine::Strata,
        }
    }
}

/// A text in the interface's language, for the few texts that are not in the locales
/// (commands and their subcommands are in English, in both languages).
pub(crate) fn w(fr: &'static str, en: &'static str) -> &'static str {
    if po_i18n::lang() == po_i18n::Lang::Fr { fr } else { en }
}

/// What was found, as of the last detection.
#[derive(Debug, Clone)]
pub struct Report {
    pub prefs: LocalPrefs,
    pub hardware: Hardware,
    pub capacity: Capacity,
    pub llama: llama::Detection,
    pub llama_version: Option<String>,
    pub strata: strata::Detection,
    /// The Strata servers answering, read-only (`/v1/status`).
    pub strata_live: Vec<strata::Live>,
}

impl Report {
    pub(crate) fn strata_install(&self) -> Option<&strata::Install> {
        self.strata.install.as_ref()
    }

    fn strata_configs(&self) -> &[strata::RunConfig] {
        self.strata_install().map(|i| i.configs.as_slice()).unwrap_or(&[])
    }

    fn has_choice(&self, kind: Kind) -> bool {
        let engine = self.prefs.engine(kind.key());
        engine.executable.is_some() || !engine.search_dirs().is_empty() || (kind == Kind::Llama && self.prefs.llama_executable().is_some())
    }
}

/// The state kept over the session.
#[derive(Default)]
pub struct Engines {
    pub report: Option<Report>,
    /// The Strata server Po started itself, the only one Po may stop.
    pub(crate) strata_server: Option<strata::Running>,
    /// Its model's identifier in the router.
    pub(crate) strata_model: Option<String>,
    /// The model this session started with the Strata Po installed (on its own port): the
    /// session owns it - stopped with it, never taken for a Strata of someone else's.
    pub(crate) po_strata: Option<String>,
    /// The small model on the second card, for the subagents.
    pub(crate) worker: Option<po_local::Supervisor>,
    pub(crate) worker_model: Option<String>,
    /// When which Strata answers was last read: menus built together (those a phone may open
    /// during a turn) read it once, not each its own probe. An action reads it again itself.
    live_read: Option<std::time::Instant>,
}

impl Engines {
    pub fn detach(&mut self) {
        if let Some(server) = self.strata_server.as_mut() {
            server.detach();
        }
        if let Some(worker) = self.worker.as_mut() {
            worker.detach();
        }
    }
}

/// What the user set for Strata, as the detection reads it.
pub(crate) fn strata_choice(prefs: &LocalPrefs) -> strata::Choice {
    let engine = prefs.engine(prefs::STRATA);
    strata::Choice {
        executable: engine.executable.map(Into::into),
        search_dir: engine.search_dir.clone().map(Into::into),
        more_dirs: engine.more_search_dirs.iter().map(Into::into).collect(),
        extra_dirs: engine.models_dirs.into_iter().map(Into::into).collect(),
    }
}

/// Detects everything: the hardware, both engines, the running Strata servers, and refreshes
/// llama.cpp's model catalog and binary in `local`.
///
/// The slow part (processes, disk) runs off the interface's thread: the screen keeps being drawn.
pub async fn detect(local: &mut LocalManager, engines: &mut Engines) {
    let ours = engines.strata_server.as_ref().map(|s| s.port);
    if let Some(scanned) = scan(ours).await {
        apply(local, engines, scanned);
    }
}

pub struct StartedServer {
    pub model_name: String,
    pub kind: Kind,
    #[allow(dead_code)]
    pub port: u16,
    pub strata: Option<po_local::strata::Running>,
    pub llama: Option<po_local::Supervisor>,
}

/// What a detection found, before it is put in the session.
pub struct Scanned {
    pub(crate) prefs: LocalPrefs,
    pub(crate) hardware: Hardware,
    pub(crate) llama: llama::Detection,
    pub(crate) llama_version: Option<String>,
    pub(crate) strata: strata::Detection,
    pub(crate) catalog: Vec<po_local::CatalogEntry>,
    pub(crate) strata_live: Vec<strata::Live>,
    pub(crate) auto_started: Option<StartedServer>,
}

/// Looks for everything - the hardware, both engines, their models, the Strata answering -
/// without touching the session: it can run in the background while the user works, and its
/// result be dropped if they cancel it. `ours`: the port of a Strata Po started.
pub async fn scan(ours: Option<u16>) -> Option<Scanned> {
    let prefs = LocalPrefs::load();
    let for_blocking = prefs.clone();
    let blocking = tokio::task::spawn_blocking(move || {
        let prefs = for_blocking;
        let hardware = Hardware::detect();
        let llama = llama::detect(&llama::Choice::from_prefs(&prefs), &llama::Env::system(&prefs));
        let version = llama.located.as_ref().and_then(|l| llama::version(&l.path, VERSION_TIMEOUT));
        let strata = strata::detect(&strata_choice(&prefs), &strata::Places::system());
        let catalog = po_local::catalog::scan_with(&prefs, &hardware, &po_local::PlanRequest::default());
        (hardware, llama, version, strata, catalog)
    })
    .await;
    let (hardware, llama, llama_version, strata, catalog) = blocking.ok()?;
    let mut ports: Vec<u16> = strata.install.iter().flat_map(|i| i.configs.iter().map(|c| c.port)).collect();
    ports.push(strata::DEFAULT_PORT);
    ports.extend(ours);
    let strata_live = strata::probe(&ports).await;
    Some(Scanned { prefs, hardware, llama, llama_version, strata, catalog, strata_live, auto_started: None })
}

/// Puts a detection in the session, and remembers where the engines are: the next session finds
/// them at once, even outside the usual places.
pub fn apply(local: &mut LocalManager, engines: &mut Engines, scanned: Scanned) {
    let Scanned { mut prefs, hardware, llama, llama_version, strata, catalog, strata_live, auto_started } = scanned;
    remember_engines(&mut prefs, &llama, &strata);

    // llama.cpp's catalog and binary feed `/local` too: one detection for both.
    let strata_files: Vec<std::path::PathBuf> = strata.install.iter().flat_map(|i| i.configs.iter().flat_map(|c| c.model_files.iter().cloned())).collect();
    local.hardware = hardware.clone();
    local.catalog = catalog.into_iter().filter(|e| !strata_files.contains(&e.path)).collect();
    let running = local.supervisor.as_ref().is_some_and(|s| s.running().is_some());
    if !running {
        local.supervisor = llama.located.as_ref().map(|l| po_local::Supervisor::with_binary(l.path.clone()));
    }
    engines.report = Some(Report { capacity: Capacity::of(&hardware), prefs, hardware, llama, llama_version, strata, strata_live });
    if let Some(started) = auto_started {
        match started.kind {
            Kind::Strata => {
                engines.strata_server = started.strata;
            }
            Kind::Llama => {
                local.supervisor = started.llama;
                local.active_model_id = Some(started.model_name);
            }
        }
    }
}

/// Writes down where each engine was found, when the user had not said: kept in `local.json`,
/// it is where the next detection looks first.
fn remember_engines(prefs: &mut LocalPrefs, llama: &llama::Detection, strata: &strata::Detection) {
    let mut changed = false;
    if let Some(found) = &llama.located
        && prefs.engine(prefs::LLAMA_CPP).executable.is_none()
        && prefs.llama_executable().is_none()
        && let Some(dir) = found.path.parent()
    {
        let engine = prefs.engine_mut(prefs::LLAMA_CPP);
        if engine.search_dir.is_none() {
            engine.search_dir = Some(dir.display().to_string());
            changed = true;
        }
    }
    if let Some(install) = &strata.install {
        let engine = prefs.engine_mut(prefs::STRATA);
        if engine.search_dir.is_none() && engine.executable.is_none() {
            engine.search_dir = Some(install.dir.display().to_string());
            changed = true;
        }
    }
    if changed {
        let _ = prefs.save();
    }
}

/// [`detect`], then the profiles of the models the session already knows are applied to it.
pub async fn detect_for(agent: &mut Agent, local: &mut LocalManager, engines: &mut Engines) {
    detect(local, engines).await;
    if let Some(report) = engines.report.as_ref() {
        crate::engines_ops::apply_session_defaults(agent, &report.prefs);
    }
}

/// Detects once, the first time; the menus then reuse it (and the running state is read again).
async fn ensure(local: &mut LocalManager, engines: &mut Engines) {
    if engines.report.is_none() {
        detect(local, engines).await;
    } else if !engines.live_read.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2)) {
        // Read just now (the menus built together, an action's own reading): not again.
        refresh_live(engines).await;
    }
}

/// Reads again which Strata answers, cheap and read-only.
async fn refresh_live(engines: &mut Engines) {
    let Some(report) = engines.report.as_mut() else { return };
    let mut ports: Vec<u16> = report.strata_configs().iter().map(|c| c.port).collect();
    ports.push(strata::DEFAULT_PORT);
    // The Strata Po installed serves on its own port.
    ports.push(po_local::install::PO_STRATA_PORT);
    if let Some(server) = engines.strata_server.as_mut() {
        if server.exited() {
            engines.strata_server = None;
        } else {
            ports.push(server.port);
        }
    }
    report.strata_live = strata::probe(&ports).await;
    engines.live_read = Some(std::time::Instant::now());
    // The model this session started on the Strata Po installed, no longer held by it as the
    // shared record says (stopped, replaced or restarted by another session): no longer its to stop.
    if let Some(mine) = &engines.po_strata
        && !crate::po_strata::mine(mine)
    {
        engines.po_strata = None;
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e9)
}

/// The machine in one line: every card, the RAM.
pub(crate) fn hardware_line(hardware: &Hardware) -> String {
    let gpus: Vec<String> = hardware
        .gpus
        .iter()
        .map(|g| t!("engines.hw.gpu", name = g.name.trim_start_matches("NVIDIA ").trim_start_matches("GeForce "), total = format!("{:.0}", g.vram_total_mib as f64 / 1024.0), free = format!("{:.1}", g.vram_free_mib as f64 / 1024.0)))
        .collect();
    let gpus = if gpus.is_empty() { t!("engines.hw.no_gpu").to_owned() } else { gpus.join(" + ") };
    t!("engines.hw.line", gpus = gpus, ram = format!("{:.0}", hardware.ram_total_mib as f64 / 1024.0))
}

/// How an origin is said.
fn llama_origin(origin: llama::Origin) -> &'static str {
    match origin {
        llama::Origin::UserPath => t!("engines.origin.user_path"),
        llama::Origin::UserFolder => t!("engines.origin.user_folder"),
        llama::Origin::EnvVar => t!("engines.origin.env"),
        llama::Origin::Path => t!("engines.origin.path"),
        llama::Origin::PackageManager => t!("engines.origin.package"),
        llama::Origin::Usual => t!("engines.origin.usual"),
        llama::Origin::NextToModels => t!("engines.origin.next_to_models"),
        llama::Origin::Wsl => t!("engines.origin.wsl"),
        llama::Origin::Po => t!("engines.origin.po"),
    }
}

fn strata_origin(origin: strata::Origin) -> &'static str {
    match origin {
        strata::Origin::UserPath => t!("engines.origin.user_path"),
        strata::Origin::UserFolder => t!("engines.origin.user_folder"),
        strata::Origin::EnvVar => t!("engines.origin.env"),
        strata::Origin::StrataSettings => t!("engines.origin.strata_settings"),
        strata::Origin::App => t!("engines.origin.strata_app"),
        strata::Origin::Po => t!("engines.origin.strata_po"),
    }
}

/// The running state of llama.cpp: started by Po, running outside Po, or stopped.
fn llama_state(local: &LocalManager, agent: &Agent) -> String {
    if let Some(running) = local.supervisor.as_ref().and_then(|s| s.running()) {
        return t!("engines.state.po", port = running.port, model = local.active_model_id.clone().unwrap_or_else(|| running.model_label()));
    }
    let outside: Vec<String> = agent
        .router()
        .models()
        .iter()
        .filter_map(|m| match &m.origin {
            Origin::Local { backend, endpoint } if backend == "llama.cpp" => Some(format!("{} ({})", m.id, endpoint.trim_end_matches("/v1"))),
            _ => None,
        })
        .collect();
    if outside.is_empty() { t!("engines.state.stopped").to_owned() } else { t!("engines.state.outside", what = outside.join(", ")) }
}

/// The ports of the llama.cpp servers the session sees that Po did not start.
fn outside_llama_ports(agent: &Agent) -> Vec<u16> {
    let mut ports: Vec<u16> = agent
        .router()
        .models()
        .iter()
        .filter_map(|m| match &m.origin {
            Origin::Local { backend, endpoint } if backend == "llama.cpp" => crate::running::port_of(endpoint),
            _ => None,
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// The running state of Strata.
fn strata_state(report: &Report, engines: &Engines) -> String {
    if report.strata_live.is_empty() {
        return t!("engines.state.stopped").to_owned();
    }
    report
        .strata_live
        .iter()
        .map(|live| {
            let by_po = engines.strata_server.as_ref().is_some_and(|s| s.port == live.port);
            let loaded = if live.loaded { t!("engines.strata.loaded") } else { t!("engines.strata.unloaded") };
            if by_po {
                t!("engines.state.po", port = live.port, model = format!("{} · {loaded}", live.model))
            } else {
                t!("engines.state.outside", what = format!("{} · {loaded} · port {}", live.model, live.port))
            }
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// One line for an engine in the overview: found or not, where, version.
fn engine_where(kind: Kind, report: &Report) -> String {
    match kind {
        Kind::Llama => match &report.llama.located {
            Some(found) => {
                let version = report.llama_version.as_deref().map(|v| format!(" · {v}")).unwrap_or_default();
                format!("{} ({}){version}", found.path.display(), llama_origin(found.origin))
            }
            None => t!("engines.not_found").to_owned(),
        },
        Kind::Strata => match report.strata_install() {
            Some(install) => {
                let product = install.product.as_deref().map(|v| format!(" · Strata {v}")).unwrap_or_default();
                let engine = install.version.as_deref().map(|v| format!(" · {} {v}", t!("engines.strata.engine"))).unwrap_or_default();
                let version = format!("{product}{engine}");
                format!("{} ({}){version}", install.dir.display(), strata_origin(install.origin))
            }
            None => t!("engines.not_found").to_owned(),
        },
    }
}

/// The llama.cpp models offered, in the catalog's order, without Strata's files.
fn llama_models(local: &LocalManager) -> Vec<(usize, &po_local::CatalogEntry)> {
    local.catalog.iter().enumerate().collect()
}

/// A llama.cpp model's detail: size, quantization, how it fits now.
fn llama_model_detail(entry: &po_local::CatalogEntry) -> String {
    let name = entry.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let quant = po_local::quant::from_name(&name).map(|q| format!(" · {q}")).unwrap_or_default();
    let fit = if !entry.plan.viable {
        t!("chat.local.does_not_fit").to_owned()
    } else if entry.fits_on_gpu() {
        t!("engines.fit_now.gpu").to_owned()
    } else if entry.plan.n_gpu_layers == 0 {
        t!("engines.fit_now.cpu").to_owned()
    } else {
        t!("engines.fit_now.partial", on = entry.plan.n_gpu_layers, total = entry.info.block_count)
    };
    format!("{}{quant} · {fit}", t!("menu.gb", n = gb(entry.info.file_size_bytes)))
}

/// A Strata model's detail.
fn strata_model_detail(config: &strata::RunConfig, report: &Report) -> String {
    let quant = config.quant.as_deref().map(|q| format!(" · {q}")).unwrap_or_default();
    let fit = if !config.is_complete() {
        t!("engines.strata.incomplete").to_owned()
    } else {
        recommend::strata_config_fit(&report.capacity, config.shard1_bytes, config.quant.as_deref()).label().to_owned()
    };
    let serving = report.strata_live.iter().any(|l| l.model == config.model_name);
    let serving = if serving { format!(" · {}", t!("engines.serving")) } else { String::new() };
    format!("{}{quant} · {fit}{serving}", t!("menu.gb", n = gb(config.size_bytes)))
}

/// A model's detail, with its profile when it has one.
fn with_profile(detail: String, prefs: &LocalPrefs, name: &str) -> String {
    let summary = crate::engines_ops::profile_summary(&prefs.model(name));
    if summary.is_empty() { detail } else { format!("{detail} · {} {summary}", t!("engines.profile.label")) }
}

/// The file names of every model on the machine, for the recommendations.
fn installed_files(local: &LocalManager, report: &Report) -> Vec<String> {
    let mut files: Vec<String> = local.catalog.iter().filter_map(|e| e.path.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    // A split model is named by its first shard: listing the second too says the same twice.
    files.extend(report.strata_configs().iter().filter_map(|c| c.model_files.first()).filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned())));
    files
}

pub(crate) fn advice_for(local: &LocalManager, report: &Report, kind: Option<Kind>) -> Vec<Advice> {
    recommend::advise(&report.capacity, &installed_files(local, report), report.strata.install.is_some())
        .into_iter()
        .filter(|a| kind.is_none_or(|k| a.card.engine == k.engine()))
        .collect()
}

/// The recommendations, as report lines.
fn advice_lines(local: &LocalManager, report: &Report, kind: Option<Kind>, reply: &mut Reply) {
    let advice = advice_for(local, report, kind);
    reply.section(t!("engines.advice.title"));
    reply.dim(hardware_line(&report.hardware));
    if report.hardware.gpus.len() > 1 {
        reply.dim(t!("engines.advice.one_card"));
    }
    if advice.is_empty() {
        reply.dim(t!("engines.advice.none"));
    }
    if kind.is_none_or(|k| k == Kind::Llama) {
        crate::engines_ops::worker_advice(local, reply);
    }
    for item in &advice {
        let mut name = format!("{} · {}", item.card.name, item.quant.name);
        if !item.card.tested {
            name.push_str(&format!(" · {}", t!("engines.untested")));
        }
        let mark = if item.chosen_installed { format!(" · {}", t!("engines.advice.installed")) } else { String::new() };
        reply.item(name, format!("{}{mark}", item.fit.label()));
        reply.dim(format!("  {}", po_i18n::text(item.card.about_key)));
        reply.dim(format!("  {}", item.reason(&report.capacity)));
        if !item.installed.is_empty() && !item.chosen_installed {
            reply.dim(format!("  {}", t!("engines.advice.have", files = item.installed.join(", "))));
        }
        if item.fit.usable() && !item.chosen_installed {
            match item.card.engine {
                Engine::LlamaCpp => {
                    reply.dim(format!("  {}", t!("engines.advice.get_llama", url = item.card.url(), file = item.quant.file)));
                    reply.dim(format!("  {}", t!("engines.advice.get_llama_hf", command = item.card.hf_command(item.quant))));
                }
                Engine::Strata => reply.dim(format!("  {}", t!("engines.advice.get_strata", quant = item.quant.name.to_ascii_lowercase()))),
            }
        }
    }
}

/// Where to get an engine that is missing.
fn install_lines(kind: Kind, report: &Report, reply: &mut Reply) {
    match kind {
        Kind::Llama => {
            reply.section(t!("engines.install.llama.title"));
            let backend = report.capacity.backend;
            let asset = match (cfg!(windows), cfg!(target_os = "macos"), backend) {
                (true, _, Some(po_local::GpuBackend::Cuda)) => t!("engines.install.llama.win_cuda"),
                (true, _, Some(_)) => t!("engines.install.llama.win_vulkan"),
                (true, _, None) => t!("engines.install.llama.win_cpu"),
                (_, true, _) => t!("engines.install.llama.mac"),
                _ => t!("engines.install.llama.linux"),
            };
            reply.plain(t!("engines.install.llama.where"));
            reply.plain(asset);
            reply.dim(t!("engines.install.llama.then"));
        }
        Kind::Strata => {
            reply.section(t!("engines.install.strata.title"));
            reply.plain(t!("engines.install.strata.private"));
            reply.dim(t!("engines.install.strata.then"));
        }
    }
}

/// What went wrong with the user's own choices, said first: a path that no longer leads
/// anywhere must not be silently ignored.
fn choice_warnings(kind: Kind, report: &Report, reply: &mut Reply) {
    let (bad_exe, bad_dir) = match kind {
        Kind::Llama => (report.llama.bad_executable.as_ref(), report.llama.bad_search_dir.as_ref()),
        Kind::Strata => (report.strata.bad_executable.as_ref(), report.strata.bad_search_dir.as_ref()),
    };
    if let Some(path) = bad_exe {
        reply.warn(t!("engines.warn.bad_exe", path = path.display(), engine = kind.name()));
    }
    if let Some(path) = bad_dir {
        reply.warn(t!("engines.warn.bad_dir", path = path.display(), engine = kind.name()));
    }
}

/// One engine, in full: where, state, models, folders.
fn engine_lines(kind: Kind, local: &LocalManager, engines: &Engines, agent: &Agent, reply: &mut Reply) {
    let Some(report) = engines.report.as_ref() else { return };
    reply.section(kind.name());
    choice_warnings(kind, report, reply);
    reply.field(t!("engines.field.where"), engine_where(kind, report));
    let state = match kind {
        Kind::Llama => llama_state(local, agent),
        Kind::Strata => strata_state(report, engines),
    };
    reply.field(t!("engines.field.state"), state);
    let folders = match kind {
        Kind::Llama => report.prefs.llama_models_dirs(),
        Kind::Strata => report.prefs.engine(prefs::STRATA).models_dirs,
    };
    if !folders.is_empty() {
        reply.field(t!("engines.field.folders"), folders.join(" ; "));
    }
    let searched = report.prefs.engine(kind.key()).search_dirs();
    if !searched.is_empty() {
        reply.field(t!("engines.field.search_dirs"), searched.join(" ; "));
    }
    match kind {
        Kind::Llama => {
            let models = llama_models(local);
            if models.is_empty() {
                reply.dim(t!("engines.llama.no_models"));
            }
            for (n, (_, entry)) in models.iter().enumerate() {
                let active = local.active_model_id.as_deref() == Some(entry.label().as_str());
                let mark = if active { " ←" } else { "" };
                reply.item(format!("{}. {}{mark}", n + 1, entry.label()), with_profile(llama_model_detail(entry), &report.prefs, &entry.label()));
            }
            if report.llama.located.is_none() {
                reply.warn(t!("engines.llama.missing_hint", cmd = "/engines llama install"));
            }
        }
        Kind::Strata => {
            if let Some(install) = report.strata_install() {
                if !install.launchable() {
                    reply.warn(t!("engines.strata.not_launchable"));
                }
                if install.configs.is_empty() {
                    reply.dim(t!("engines.strata.no_configs"));
                }
                for (n, config) in install.configs.iter().enumerate() {
                    reply.item(format!("{}. {}", n + 1, config.model_name), with_profile(strata_model_detail(config, report), &report.prefs, &config.model_name));
                }
                if let Some(data) = &install.data_dir {
                    reply.dim(t!("engines.strata.data_dir", path = data.display()));
                }
                for other in &report.strata.others {
                    reply.dim(t!("engines.strata.other", path = other.display()));
                }
            } else if !report.strata_live.is_empty() {
                reply.dim(t!("engines.strata.live_only"));
            }
        }
    }
}

/// `/moteurs` without a menu (line mode, or `etat`): everything.
fn overview_lines(local: &LocalManager, engines: &Engines, agent: &Agent, reply: &mut Reply) {
    let Some(report) = engines.report.as_ref() else { return };
    reply.section(t!("engines.title"));
    reply.dim(hardware_line(&report.hardware));
    for kind in Kind::ALL {
        engine_lines(kind, local, engines, agent, reply);
    }
    if crate::engines_ops::worker_gpu(&local.hardware, &report.prefs).is_some() {
        reply.section(t!("engines.worker.title"));
        reply.field(t!("engines.field.state"), crate::engines_ops::worker_state(engines));
    }
    reply.field(t!("engines.game.label"), if report.prefs.game_mode { t!("engines.game.on") } else { t!("engines.game.off") });
    advice_lines(local, report, None, reply);
    reply.dim(t!("engines.how", cmd = "/engines"));
}

/// Puts the engines back into `local` once the work is done, whatever the path taken.
async fn with_engines<T>(local: &mut LocalManager, work: impl AsyncFnOnce(&mut LocalManager, &mut Engines) -> T) -> T {
    let mut engines = std::mem::take(&mut local.engines);
    let out = work(local, &mut engines).await;
    local.engines = engines;
    out
}

/// `/moteurs …`, typed or chosen in a menu.
pub async fn command(agent: &mut Agent, local: &mut LocalManager, words: &[&str], reply: &mut Reply) {
    crate::setup::absorb(local);
    with_engines(local, async |local, engines| run(agent, local, engines, words, reply).await).await;
    crate::engines_ops::apply_session_defaults(agent, &LocalPrefs::load());
}

async fn run(agent: &mut Agent, local: &mut LocalManager, engines: &mut Engines, words: &[&str], reply: &mut Reply) {
    let first = words.first().copied();
    match first {
        None | Some("etat" | "état" | "status" | "tout" | "all") => {
            ensure(local, engines).await;
            overview_lines(local, engines, agent, reply);
            return;
        }
        Some("detecter" | "détecter" | "detect" | "redetecter" | "rescan") => {
            detect_for(agent, local, engines).await;
            reply.accent(t!("engines.detected"));
            overview_lines(local, engines, agent, reply);
            return;
        }
        Some("conseils" | "conseil" | "advice" | "recommendations" | "recommandations") => {
            ensure(local, engines).await;
            if let Some(report) = engines.report.as_ref() {
                advice_lines(local, report, None, reply);
            }
            return;
        }
        Some("jeu" | "game") => {
            crate::engines_ops::set_game(words.get(1).copied(), reply);
            return;
        }
        Some("journal" | "log" | "logs") => {
            ensure(local, engines).await;
            crate::engines_ops::log_lines(words.get(1).copied().unwrap_or("llama"), local, engines, reply);
            return;
        }
        Some("worker" | "second" | "renfort") => {
            ensure(local, engines).await;
            let (game, rest) = game_word(words.get(2..).unwrap_or(&[]));
            match words.get(1).copied() {
                Some("demarrer" | "démarrer" | "start") => crate::engines_ops::start_worker(agent, local, engines, &rest, game || LocalPrefs::load().game_mode, reply).await,
                Some("arreter" | "arrêter" | "stop") => {
                    if crate::engines_ops::stop_worker(agent, engines).await {
                        reply.accent(t!("engines.worker.stopped"));
                    } else {
                        reply.dim(t!("engines.worker.none"));
                    }
                }
                _ => {
                    reply.section(t!("engines.worker.title"));
                    reply.field(t!("engines.field.state"), crate::engines_ops::worker_state(engines));
                    crate::engines_ops::worker_advice(local, reply);
                }
            }
            return;
        }
        Some(verb @ ("demarrer" | "démarrer" | "start" | "info" | "infos" | "modele" | "modèle" | "model")) => {
            ensure(local, engines).await;
            let (game, fragment) = game_word(&words[1..]);
            let models = crate::engines_ops::all_models(local, engines.report.as_ref());
            let found = crate::engines_ops::find(&models, &fragment);
            match found.as_slice() {
                [] => reply.warn(t!("engines.find.none", fragment = fragment)),
                [model] => match verb {
                    "info" | "infos" => crate::engines_ops::info_lines(model, local, engines.report.as_ref(), reply),
                    "modele" | "modèle" | "model" => engine_lines(model.kind(), local, engines, agent, reply),
                    _ => start_model(model, agent, local, engines, game, reply).await,
                },
                several => {
                    reply.plain(t!("engines.find.several", fragment = fragment));
                    for model in several {
                        reply.item(model.name(), model.kind().name());
                    }
                }
            }
            return;
        }
        Some("reglage" | "réglage" | "setting" | "settings") => {
            match (words.get(1), words.get(2), words.get(3..)) {
                (Some(model), Some(reset), _) if matches!(*reset, "defaut" | "défaut" | "default") && words.len() == 3 => crate::engines_ops::reset_profile(agent, model, reply),
                (Some(model), Some(key), Some(value)) if !value.is_empty() => crate::engines_ops::set_setting(agent, model, key, &value.join(" "), reply),
                _ => reply.warn(t!("engines.profile.usage", cmd = "/engines setting")),
            }
            return;
        }
        _ => {}
    }
    let Some(kind) = first.and_then(Kind::parse) else {
        reply.warn(t!("engines.usage", cmd = "/engines"));
        return;
    };
    let action = words.get(1).copied();
    let rest = words.get(2..).map(|r| r.join(" ")).unwrap_or_default();
    ensure(local, engines).await;
    match action {
        None | Some("etat" | "état" | "status") => engine_lines(kind, local, engines, agent, reply),
        Some("conseils" | "advice" | "recommendations") => {
            if let Some(report) = engines.report.as_ref() {
                advice_lines(local, report, Some(kind), reply);
            }
        }
        // llama.cpp on Windows: Po installs the version it checked (or `latest`) in its own folder.
        Some("installer" | "install") if kind == Kind::Llama && installs(kind) => {
            let which = crate::engine_installs::Which::parse(words.get(2).copied());
            let outcome = crate::engine_installs::install_llama(which, &|stage, done, total| {
                let stage = match stage {
                    po_local::install::Stage::Downloading => format!("{} {} / {} Mo", t!("installs.stage.downloading"), done >> 20, total >> 20),
                    po_local::install::Stage::Verifying => t!("installs.stage.verifying").to_owned(),
                    po_local::install::Stage::Extracting => t!("installs.stage.extracting").to_owned(),
                    po_local::install::Stage::Testing => t!("installs.stage.testing").to_owned(),
                    po_local::install::Stage::Activating => t!("installs.stage.activating").to_owned(),
                    po_local::install::Stage::Done => t!("installs.stage.done").to_owned(),
                };
                po_tui::set_progress(Some(format!("llama.cpp · {stage}")));
            })
            .await;
            po_tui::set_progress(None);
            match outcome {
                Ok(installed) => {
                    reply.accent(t!("installs.installed", folder = installed.folder, path = installed.path.display()));
                    detect(local, engines).await;
                }
                Err(error) => {
                    crate::diagnose::record("install llama.cpp", error.clone());
                    reply.warn(error);
                    reply.dim(t!("diagnose.hint"));
                    if let Some(report) = engines.report.as_ref() {
                        install_lines(kind, report, reply);
                    }
                }
            }
        }
        // Strata: Po installs the version it recommends in its own folder, in the background; the
        // user's own Strata, if any, is left as it is.
        Some("installer" | "install") if kind == Kind::Strata && installs(kind) => {
            match crate::engine_installs::start_strata_install(words.get(2).map(|w| (*w).to_owned())) {
                Ok(()) => {
                    reply.accent(t!("installs.strata.started"));
                    reply.dim(t!("installs.strata.isolated"));
                }
                Err(error) => reply.warn(error),
            }
        }
        Some("installer" | "install" | "obtenir" | "get" | "ou" | "où" | "where") => {
            if let Some(report) = engines.report.as_ref() {
                install_lines(kind, report, reply);
            }
        }
        // A model of the Strata Po installed, downloaded and prepared by it: `/engines strata add
        // compact` (Qwen4's tiers), the bytes written followed in the status line.
        Some("ajouter" | "add") if kind == Kind::Strata => {
            let Some(size) = words.get(2).copied() else {
                reply.warn(t!("installs.strata.add_family"));
                return;
            };
            let outcome = crate::engine_installs::add_strata_model_with(size, words.get(3).copied(), &|done| {
                po_tui::set_progress(Some(format!("Strata {size} · {} {} Mo", t!("installs.stage.downloading"), done >> 20)));
            })
            .await;
            po_tui::set_progress(None);
            match outcome {
                Ok(model) => {
                    reply.accent(t!("installs.strata.added", model = model));
                    detect(local, engines).await;
                }
                Err(error) => {
                    crate::diagnose::record(format!("strata add {size}"), error.clone());
                    reply.warn(error);
                }
            }
        }
        // A recommended model downloaded and checked: `/engines llama download [model] [quant]`.
        Some("telecharger" | "télécharger" | "download") if kind == Kind::Llama => {
            let (query, quant) = (words.get(2).copied(), words.get(3).copied());
            let outcome = crate::engine_installs::download_model(query, quant, &|done, total| {
                po_tui::set_progress(Some(format!("{} {} / {} Mo", t!("installs.stage.downloading"), done >> 20, total >> 20)));
            })
            .await;
            po_tui::set_progress(None);
            match outcome {
                Ok(path) => {
                    reply.accent(t!("models.downloaded", path = path.display()));
                    detect(local, engines).await;
                }
                Err(error) => reply.warn(error),
            }
        }
        Some("detecter" | "détecter" | "detect") => {
            detect(local, engines).await;
            reply.accent(t!("engines.detected"));
            engine_lines(kind, local, engines, agent, reply);
        }
        Some("demarrer" | "démarrer" | "start" | "lancer" | "charger" | "load") => {
            let (game, fragment) = game_word(words.get(2..).unwrap_or(&[]));
            start(kind, agent, local, engines, &fragment, game, reply).await
        }
        Some("journal" | "log" | "logs") => crate::engines_ops::log_lines(kind.word(), local, engines, reply),
        Some("arreter" | "arrêter" | "stop") => stop(kind, agent, local, engines, reply).await,
        Some("nettoyer" | "clean" | "purger" | "purge" | "tuer" | "kill") => clean(kind, engines, reply).await,
        Some("dossier" | "folder" | "chercher" | "search") => set_folder(kind, local, engines, &rest, reply).await,
        Some("oublier" | "forget") => forget_folder(kind, local, engines, &rest, reply).await,
        Some("executable" | "exécutable" | "exe" | "chemin" | "path") => set_executable(kind, local, engines, &rest, reply).await,
        Some("modeles" | "modèles" | "models") => add_models_dir(kind, local, engines, &rest, reply).await,
        Some("retirer" | "remove") => remove_models_dir(kind, local, engines, &rest, reply).await,
        Some("auto" | "automatique" | "reset") => {
            let mut prefs = LocalPrefs::load();
            prefs.reset_engine(kind.key());
            save(&prefs, reply);
            detect(local, engines).await;
            reply.accent(t!("engines.reset", engine = kind.name()));
            engine_lines(kind, local, engines, agent, reply);
        }
        Some(other) => reply.warn(t!("engines.unknown_action", action = other, cmd = format!("/engines {}", kind.word()))),
    }
}

fn save(prefs: &LocalPrefs, reply: &mut Reply) -> bool {
    match prefs.save() {
        Ok(path) => {
            reply.dim(t!("cmd.local.saved", path = path.display()));
            true
        }
        Err(err) => {
            reply.warn(t!("cmd.local.pref_failed", err = err));
            false
        }
    }
}

async fn set_folder(kind: Kind, local: &mut LocalManager, engines: &mut Engines, raw: &str, reply: &mut Reply) {
    let dir = prefs::clean_path(raw);
    if dir.is_empty() || !std::path::Path::new(&dir).is_dir() {
        reply.warn(t!("engines.usage.folder", cmd = format!("/engines {} folder", kind.word())));
        return;
    }
    // Checked before anything is saved: a folder that does not hold the engine would only
    // leave a warning behind at every detection.
    let holds = match kind {
        Kind::Llama => llama::find_in_dir(std::path::Path::new(&dir), llama::exe_name(), 4).is_some(),
        Kind::Strata => !strata::installs_under(std::path::Path::new(&dir)).is_empty(),
    };
    if !holds {
        reply.warn(t!("engines.folder.not_found", engine = kind.name(), dir = dir));
        return;
    }
    let mut prefs = LocalPrefs::load();
    if !prefs.add_search_dir(kind.key(), &dir) {
        reply.dim(t!("engines.folder.already", dir = dir));
        return;
    }
    if !save(&prefs, reply) {
        return;
    }
    detect(local, engines).await;
    let found = engines.report.as_ref().map(|r| engine_where(kind, r)).unwrap_or_default();
    reply.accent(t!("engines.folder.found", engine = kind.name(), path = found));
}

/// Forgets one of an engine's search folders, by its number in the list or its path.
async fn forget_folder(kind: Kind, local: &mut LocalManager, engines: &mut Engines, raw: &str, reply: &mut Reply) {
    let mut prefs = LocalPrefs::load();
    let folders = prefs.engine(kind.key()).search_dirs();
    let raw = raw.trim();
    let target = raw.parse::<usize>().ok().and_then(|n| folders.get(n.wrapping_sub(1)).cloned()).unwrap_or_else(|| raw.to_owned());
    if !prefs.remove_search_dir(kind.key(), &target) {
        reply.warn(t!("engines.folder.not_listed", dir = target));
        return;
    }
    if !save(&prefs, reply) {
        return;
    }
    detect(local, engines).await;
    reply.accent(t!("engines.folder.forgotten", dir = target));
}

/// Tells Po where an engine it did not find is, from the phone or a session: a folder that holds
/// it (searched first from now on), or its executable. Checked before it is kept: what does not
/// hold the engine is refused, saying so.
pub(crate) fn locate(engine: &str, raw: &str) -> Result<String, String> {
    let kind = match engine {
        "llama.cpp" | "llama" | "llama-cpp" => Kind::Llama,
        "strata" => Kind::Strata,
        other => return Err(t!("engines.locate.not_this", engine = other).to_owned()),
    };
    let path = prefs::clean_path(raw);
    let target = std::path::Path::new(&path);
    if path.is_empty() || !target.exists() {
        return Err(t!("engines.locate.missing", path = path).to_owned());
    }
    let mut prefs = LocalPrefs::load();
    if target.is_dir() {
        let holds = match kind {
            Kind::Llama => llama::find_in_dir(target, llama::exe_name(), 4).is_some(),
            Kind::Strata => !strata::installs_under(target).is_empty() || strata::install_from_path(target).is_some(),
        };
        if !holds {
            return Err(t!("engines.folder.not_found", engine = kind.name(), dir = path).to_owned());
        }
        prefs.add_search_dir(kind.key(), &path);
    } else {
        if !executable_ok(kind, target) {
            return Err(t!("engines.exe.rejected", path = path, engine = kind.name()).to_owned());
        }
        prefs.set_executable(kind.key(), Some(&path));
    }
    prefs.save().map_err(|e| t!("cmd.local.pref_failed", err = e).to_owned())?;
    Ok(t!("engines.locate.kept", engine = kind.name(), path = path).to_owned())
}

/// Is this path one the engine can use as its executable?
fn executable_ok(kind: Kind, path: &std::path::Path) -> bool {
    match kind {
        Kind::Llama => {
            if path.is_dir() {
                return llama::find_in_dir(path, llama::exe_name(), 3).is_some();
            }
            path.is_file() && path.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("llama-server"))
        }
        Kind::Strata => strata::install_from_path(path).is_some(),
    }
}

async fn set_executable(kind: Kind, local: &mut LocalManager, engines: &mut Engines, raw: &str, reply: &mut Reply) {
    let path = prefs::clean_path(raw);
    let usage = || t!("engines.usage.exe", cmd = format!("/engines {} executable", kind.word()), what = match kind {
        Kind::Llama => t!("engines.exe.llama"),
        Kind::Strata => t!("engines.exe.strata"),
    });
    if path.is_empty() {
        reply.warn(usage());
        return;
    }
    if !executable_ok(kind, std::path::Path::new(&path)) {
        reply.warn(t!("engines.exe.rejected", path = path, engine = kind.name()));
        reply.dim(usage());
        return;
    }
    if kind == Kind::Llama && local.supervisor.as_ref().is_some_and(|s| s.running().is_some()) {
        reply.dim(t!("engines.exe.after_stop"));
    }
    let mut prefs = LocalPrefs::load();
    prefs.set_executable(kind.key(), Some(&path));
    if !save(&prefs, reply) {
        return;
    }
    detect(local, engines).await;
    let found = engines.report.as_ref().map(|r| engine_where(kind, r)).unwrap_or_default();
    reply.accent(t!("engines.exe.set", engine = kind.name(), path = found));
}

async fn add_models_dir(kind: Kind, local: &mut LocalManager, engines: &mut Engines, raw: &str, reply: &mut Reply) {
    let dir = prefs::clean_path(raw);
    if dir.is_empty() || !std::path::Path::new(&dir).is_dir() {
        reply.warn(t!("engines.usage.models", cmd = format!("/engines {} models", kind.word())));
        return;
    }
    let mut prefs = LocalPrefs::load();
    if !prefs.add_engine_models_dir(kind.key(), &dir) {
        reply.dim(t!("engines.models.already", dir = dir));
    } else if !save(&prefs, reply) {
        return;
    }
    detect(local, engines).await;
    let count = match kind {
        Kind::Llama => local.catalog.len(),
        Kind::Strata => engines.report.as_ref().map(|r| r.strata_configs().len()).unwrap_or(0),
    };
    reply.accent(t!("engines.models.found", engine = kind.name(), n = count));
    if kind == Kind::Strata && count == 0 {
        reply.dim(t!("engines.strata.models_hint"));
    }
}

async fn remove_models_dir(kind: Kind, local: &mut LocalManager, engines: &mut Engines, raw: &str, reply: &mut Reply) {
    let mut prefs = LocalPrefs::load();
    let folders = match kind {
        Kind::Llama => prefs.llama_models_dirs(),
        Kind::Strata => prefs.engine(prefs::STRATA).models_dirs,
    };
    let raw = prefs::clean_path(raw);
    let target = raw.parse::<usize>().ok().and_then(|n| folders.get(n.wrapping_sub(1)).cloned()).unwrap_or(raw);
    if target.is_empty() || !prefs.remove_engine_models_dir(kind.key(), &target) {
        reply.warn(t!("engines.models.not_saved", dir = target));
        return;
    }
    if save(&prefs, reply) {
        detect(local, engines).await;
        reply.accent(t!("engines.models.removed", dir = target));
    }
}

/// The model the user designated: its number in the list, or its name.
fn pick<'a, T>(items: &'a [T], raw: &str, name: impl Fn(&T) -> String) -> Option<&'a T> {
    match raw.parse::<usize>() {
        Ok(n) => items.get(n.wrapping_sub(1)),
        Err(_) => {
            let wanted = raw.to_lowercase();
            items.iter().find(|i| name(i).to_lowercase() == wanted).or_else(|| items.iter().find(|i| !wanted.is_empty() && name(i).to_lowercase().contains(&wanted)))
        }
    }
}

/// A trailing "jeu" / "game" asks for game mode; the rest is the model.
fn game_word(words: &[&str]) -> (bool, String) {
    let game = words.last().is_some_and(|w| matches!(*w, "jeu" | "game" | "--game" | "-g"));
    let words = if game { &words[..words.len() - 1] } else { words };
    (game, words.join(" "))
}

async fn start(kind: Kind, agent: &mut Agent, local: &mut LocalManager, engines: &mut Engines, raw: &str, game: bool, reply: &mut Reply) {
    let model = match kind {
        Kind::Llama => pick(&llama_models(local), raw, |(_, e)| e.label()).map(|(i, e)| crate::engines_ops::Model::Llama(*i, e.label())),
        Kind::Strata => engines.report.as_ref().and_then(|r| r.strata_install()).and_then(|inst| {
            let index = pick(&inst.configs, raw, |c| c.model_name.clone()).and_then(|c| inst.configs.iter().position(|x| x.path == c.path))?;
            Some(crate::engines_ops::Model::Strata(index, inst.configs[index].model_name.clone()))
        }),
    };
    match model {
        Some(model) => start_model(&model, agent, local, engines, game, reply).await,
        None if kind == Kind::Strata && engines.report.as_ref().is_some_and(|r| r.strata_install().is_none()) => reply.warn(t!("engines.strata.missing")),
        None => reply.warn(t!("engines.start.which", cmd = format!("/engines {} start", kind.word()))),
    }
}

/// Starts a model with its profile, in game mode if asked or set, its loading shown meanwhile.
pub(crate) async fn start_model(model: &crate::engines_ops::Model, agent: &mut Agent, local: &mut LocalManager, engines: &mut Engines, game: bool, reply: &mut Reply) {
    let prefs = LocalPrefs::load();
    let game = game || prefs.game_mode;
    // The active profile's settings for this model ("<model>-<profil>") apply at the start too:
    // the same switch as the session's sampling.
    let mut profile = crate::engines_ops::effective_profile(&prefs, model.name(), agent.role());
    // Cards chosen for it that are no longer there (a card removed, another kind): Po chooses
    // for this start, and says so; the choice stays saved for when the card is back.
    if let Some(placement) = &profile.placement {
        let hardware = po_local::Hardware::detect();
        if let Err(why) = placement.check(&hardware) {
            reply.warn(t!("local.placement.not_here", model = model.name(), why = why));
            profile.placement = None;
            // The layer counts measured on those cards would not fit the ones left: the plan decides.
            profile.tuned = profile.tuned.as_deref().and_then(po_local::prefs::tuned_without_layers);
        }
    }
    match model {
        crate::engines_ops::Model::Llama(index, label) => {
            if local.supervisor.is_none() {
                reply.warn(t!("chat.localui.server_missing_install"));
                return;
            }
            let progress = crate::engines_ops::follow_llama(label.clone());
            let result = local.activate_with(index + 1, agent, &profile, game).await;
            drop(progress);
            match result {
                Ok(message) => reply.accent(message),
                Err(err) => {
                    crate::diagnose::record(format!("start {label} (llama.cpp)"), err.clone());
                    reply.warn(err);
                    reply.dim(t!("diagnose.hint"));
                }
            }
        }
        crate::engines_ops::Model::Strata(index, _) => start_strata(agent, engines, &(index + 1).to_string(), &profile, game, reply).await,
    }
}

async fn start_strata(agent: &mut Agent, engines: &mut Engines, raw: &str, profile: &po_local::prefs::ModelProfile, game: bool, reply: &mut Reply) {
    refresh_live(engines).await;
    let Some(report) = engines.report.as_ref() else { return };
    let Some(install) = report.strata_install().cloned() else {
        reply.warn(t!("engines.strata.missing"));
        return;
    };
    let Some(config) = pick(&install.configs, raw, |c| c.model_name.clone()).cloned() else {
        reply.warn(t!("engines.start.which", cmd = "/engines strata start"));
        return;
    };
    // Already served: nothing to start, only to make sure the session knows it.
    if let Some(live) = report.strata_live.iter().find(|l| l.model == config.model_name).cloned() {
        register_strata(agent, engines, &live.model, live.port).await;
        reply.accent(t!("engines.strata.already", model = live.model, port = live.port));
        return;
    }
    // Another model served by a Strata no Po started: never stopped behind the user's back. One a
    // Po started (an earlier Po, the model or its variant) gives the card back: switching models
    // is the user's choice of the moment.
    let ours = engines.strata_server.as_ref().map(|s| s.port);
    // The Strata Po installed serves on its own port: Po's, never an outside one.
    let po_port = po_local::install::PO_STRATA_PORT;
    let po_live = report.strata_live.iter().any(|l| l.port == po_port);
    // Whatever is stopped below, nothing is until Po's Strata may be stopped too (else this session
    // would lose its model for nothing).
    if let Some(why) = po_strata_busy().await {
        reply.warn(why);
        return;
    }
    if let Some(other) = report.strata_live.iter().find(|l| Some(l.port) != ours && l.port != po_port).cloned() {
        if !strata::started_by_po(other.port) {
            reply.warn(t!("engines.strata.outside_busy", model = other.model, port = other.port));
            return;
        }
        // Another session (or Po Labs) is writing with it: never cut off mid-answer.
        if server_writing(other.port).await {
            reply.warn(t!("engines.switch.writing", model = other.model));
            return;
        }
        reply.dim(t!("engines.strata.switching", model = other.model));
        unregister_strata(agent, engines);
        crate::background::stop_server_on(other.port);
        for _ in 0..100 {
            if po_local::supervisor::port_is_free(other.port) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        refresh_live(engines).await;
    }
    // Another model on the Strata Po installed: it gives the memory back first (unless it is
    // writing), whichever Strata starts the next one.
    if po_live && !stop_po_strata(agent, engines, reply).await {
        return;
    }
    let Some(report) = engines.report.as_ref() else { return };
    // A model the Strata Po installed prepared itself: only it starts that one (its program
    // missing: said, never handed to the user's Strata).
    if config.po_launch.is_some() {
        if po_local::install::active_strata().is_none() {
            reply.warn(t!("optimize.strata_needs_po"));
            return;
        }
        let hardware = po_local::Hardware::detect();
        if let Err(why) = config.check_resources(&hardware) {
            reply.warn(why.to_string());
            return;
        }
        start_po_strata(agent, engines, &config, profile, reply).await;
        return;
    }
    if !install.launchable() && !crate::engine_installs::uses_po_strata() {
        reply.warn(t!("engines.strata.not_launchable"));
        return;
    }
    // Safety check: ensure sufficient RAM and VRAM before launching
    let hardware = po_local::Hardware::detect();
    if let Err(why) = config.check_resources(&hardware) {
        reply.warn(why.to_string());
        return;
    }
    // Prevent duplicate engines if an engine is already running
    if po_local::strata::is_engine_running() && report.strata_live.is_empty() {
        reply.warn(t!("engines.strata.engine_already_running"));
        reply.dim(t!("engines.strata.engine_already_running_hint"));
        return;
    }
    // The Strata Po installed, chosen by the user (the same model files, started by it), or a
    // model it prepared itself (only it can start that one).
    if crate::engine_installs::uses_po_strata() || config.po_launch.is_some() {
        start_po_strata(agent, engines, &config, profile, reply).await;
        return;
    }
    // Check if the configured port is free: NEVER silently fall back to free_port() for large models!
    if !po_local::supervisor::port_is_free(config.port) {
        reply.warn(t!("engines.strata.port_busy", port = config.port));
        reply.dim(t!("engines.strata.port_busy_hint"));
        return;
    }
    // Switching model: the one Po started gives the card back first.
    if let Some(server) = engines.strata_server.take() {
        reply.dim(t!("engines.strata.switching", model = server.config.model_name));
        unregister_strata(agent, engines);
        server.stop().await;
    }
    let port = config.port;
    reply.dim(t!("engines.strata.starting", model = config.model_name, port = port));
    let overrides = match crate::engines_ops::strata_start_overrides(profile, game) {
        Ok(overrides) => overrides,
        Err(why) => {
            reply.warn(why);
            return;
        }
    };
    if let Some(name) = &profile.preset {
        reply.dim(t!("engines.strata.preset", name = name));
    }
    let progress = crate::engines_ops::follow_strata(config.model_name.clone(), port, &config.path);
    let cancel = po_tui::load_cancel_cell();
    let result = match strata::preflight(&config, port).await {
        Ok(()) => strata::start_watch(&install, &config, port, strata::READY_TIMEOUT, &overrides, Some(cancel)).await,
        Err(err) => Err(err),
    };
    drop(progress);
    match result {
        Ok(server) => {
            let secs = server.started_at.elapsed().as_secs();
            engines.strata_server = Some(server);
            register_strata(agent, engines, &config.model_name, port).await;
            // Started by hand: a pause a script put on the engine is over.
            po_local::hold::clear();
            refresh_live(engines).await;
            reply.accent(t!("engines.strata.started", model = config.model_name, port = port, secs = secs));
        }
        Err(err) => reply.warn(err.to_string()),
    }
}

/// Starts a model with the Strata Po installed (see [`po_local::install::launch_strata`]): the
/// files of the user's config used in place, on Po's own port, then known to the session. The
/// user's config details (a preset, a control vector) are theirs: this Strata starts the model
/// as its makers set it.
async fn start_po_strata(agent: &mut Agent, engines: &mut Engines, config: &strata::RunConfig, profile: &po_local::prefs::ModelProfile, reply: &mut Reply) {
    let Some(program) = po_local::install::active_strata() else {
        reply.warn(t!("optimize.strata_needs_po"));
        return;
    };
    // The user's files (by the size Strata knows them by), or a model it prepared itself.
    let Some(model) = po_local::install::StrataModel::of(config) else {
        reply.warn(t!("engines.strata.missing"));
        return;
    };
    let context_k = profile.context.map(|c| (c / 1024).max(8)).unwrap_or_else(|| po_local::install::default_context_k(config));
    let port = po_local::install::PO_STRATA_PORT;
    if let Some(server) = engines.strata_server.take() {
        reply.dim(t!("engines.strata.switching", model = server.config.model_name));
        unregister_strata(agent, engines);
        server.stop().await;
    }
    if !stop_po_strata(agent, engines, reply).await {
        return;
    }
    reply.dim(t!("engines.strata.po_starting", model = config.model_name, port = port));
    crate::po_strata::begin(&config.model_name, crate::po_strata::LOADING);
    let started = std::time::Instant::now();
    // Shown while it loads, here and in the other sessions, as the other engines' starts are.
    let activity = po_local::activity::begin(config.model_name.clone(), po_local::activity::Action::Start, t!("engines.progress.starting"));
    let result = tokio::task::spawn_blocking({
        let program = program.clone();
        let extra = profile.tuned.as_deref().map(|t| t.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap_or_default();
        let extra = crate::engine_share::with_session_slots(&model, extra, crate::engine_share::open_sessions());
        move || po_local::install::launch_strata(&program, &model, context_k, port, &extra)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    drop(activity);
    match result {
        Ok(_) => {
            // The session knows the model by the name the server gives it (its run's name).
            let served = strata::probe(&[port]).await.into_iter().next().map(|l| l.model).unwrap_or_else(|| config.model_name.clone());
            register_strata(agent, engines, &served, port).await;
            engines.po_strata = Some(served.clone());
            crate::po_strata::ready(&served, None);
            po_local::hold::clear();
            reply.accent(t!("engines.strata.started", model = served, port = port, secs = started.elapsed().as_secs()));
        }
        Err(why) => {
            crate::po_strata::clear_if_mine();
            crate::diagnose::record(format!("start {} (Strata installed by Po)", config.model_name), why.clone());
            reply.warn(t!("engines.strata.po_failed", why = why));
            reply.dim(t!("diagnose.hint"));
        }
    }
}

/// Stops what the Strata Po installed serves on its own port, if anything: never while it is
/// writing an answer (another session's, Po Labs'). Returns whether the port is free.
pub(crate) async fn stop_po_strata(agent: &mut Agent, engines: &mut Engines, reply: &mut Reply) -> bool {
    let port = po_local::install::PO_STRATA_PORT;
    // An optimization holds it even between two tries, its port free then.
    if let Some(why) = po_strata_busy().await {
        reply.warn(why);
        return false;
    }
    if po_local::supervisor::port_is_free(port) {
        engines.po_strata = None;
        return true;
    }
    if let Some(model) = &engines.po_strata {
        reply.dim(t!("engines.strata.switching", model = model));
    }
    // This session's model stays its own until the port is really free.
    if !stop_po_strata_port().await {
        reply.warn(t!("engines.strata.po_not_stopped", port = port));
        return false;
    }
    if let Some(model) = engines.po_strata.take() {
        agent.router_mut().remove_model(&model);
    }
    true
}

/// Why the Strata Po installed may not be stopped now, if it may not: an optimization is measuring
/// with it, a model is loading there (another session's start), or it is writing an answer.
async fn po_strata_busy() -> Option<String> {
    let port = po_local::install::PO_STRATA_PORT;
    // What another process of Po is doing with it, as it wrote down (any process: the service, a
    // session, `po optimize`).
    match crate::po_strata::busy() {
        Some(crate::po_strata::Busy::Optimizing) => return Some(t!("engines.strata.po_optimizing").to_owned()),
        Some(crate::po_strata::Busy::Loading(model)) => return Some(t!("engines.strata.po_loading", model = model).to_owned()),
        None => {}
    }
    let live = strata::probe(&[port]).await.into_iter().next()?;
    if server_writing(port).await {
        return Some(t!("engines.switch.writing", model = live.model).to_owned());
    }
    None
}

/// What a session's exit did with the model it started on the Strata Po installed.
#[derive(Debug, PartialEq)]
pub(crate) enum OwnStop {
    Stopped,
    /// Still writing (another session uses it): handed to the background, `po unload` stops it.
    Kept,
    /// Not this session's any more (replaced, restarted by another, gone): left alone.
    NotMine,
}

/// Stops the model this session started on the Strata Po installed, if it still holds it (as
/// the shared record says) and it is not writing: another session's model is never stopped in its
/// place, and one still in use is handed over rather than left to nobody.
pub(crate) async fn stop_own_po_strata(model: &str) -> OwnStop {
    let port = po_local::install::PO_STRATA_PORT;
    if !crate::po_strata::mine(model) {
        return OwnStop::NotMine;
    }
    if server_writing(port).await {
        crate::po_strata::keep_in_background(model);
        let info = po_local::BackgroundServerInfo {
            pid: None,
            port,
            engine: "strata".into(),
            model: model.to_owned(),
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            started_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
        };
        let _ = info.save();
        return OwnStop::Kept;
    }
    if stop_po_strata_port().await { OwnStop::Stopped } else { OwnStop::Kept }
}

/// Stops the server on the Strata-of-Po port: by Strata itself, else (no Strata of Po's left, or
/// it failed) the process listening there - that port is Po's alone. Waits for it to be free.
/// Frees the port of the Strata Po installed when its server runs empty: its model unloaded (from
/// the app, `/model unload`, its own idle timeout) leaves the server up, holding the port with no
/// model in memory, and a model shown nowhere must not block what needs the port (an
/// optimization, a model's preparation). Stopped only when Strata says itself that nothing is
/// loaded or being answered and no process of Po is loading or measuring with it. True when the
/// port is free.
pub(crate) async fn free_idle_po_strata() -> bool {
    let port = po_local::install::PO_STRATA_PORT;
    if po_local::supervisor::port_is_free(port) {
        return true;
    }
    if crate::po_strata::busy().is_some() {
        return false;
    }
    let Some(live) = strata::probe(&[port]).await.into_iter().next() else { return false };
    if live.loaded || live.in_flight > 0 || server_writing(port).await {
        return false;
    }
    stop_po_strata_port().await
}

pub(crate) async fn stop_po_strata_port() -> bool {
    let port = po_local::install::PO_STRATA_PORT;
    let stopped = match po_local::install::active_strata() {
        Some(program) => tokio::task::spawn_blocking(move || po_local::install::stop_strata(&program, port)).await.map(|r| r.is_ok()).unwrap_or(false),
        None => false,
    };
    if !stopped || !po_local::supervisor::port_is_free(port) {
        for _ in 0..25 {
            if po_local::supervisor::port_is_free(port) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        // Killed by its port only when what listens there is still a Strata: a program that
        // took the port meanwhile is not Po's to stop.
        if !po_local::supervisor::port_is_free(port) && !strata::probe(&[port]).await.is_empty() {
            crate::background::stop_server_on(port);
        }
    }
    for _ in 0..100 {
        if po_local::supervisor::port_is_free(port) {
            // Nothing served there any more: its record (shared, background) goes with it.
            crate::po_strata::clear();
            if po_local::BackgroundServerInfo::load().is_some_and(|b| b.engine == "strata" && b.port == port) {
                po_local::BackgroundServerInfo::forget();
            }
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    false
}

/// Makes sure the session's Strata model runs with the start settings of the active profile
/// (`<model>-<profil>`: preset, context, cache, cards, template): checked against how it was
/// started, and started again when they differ, then checked again. `quiet`: says nothing when
/// all is already right. Returns whether it is right in the end.
pub(crate) async fn ensure_profile_applied(agent: &mut Agent, local: &mut LocalManager, quiet: bool, reply: &mut Reply) -> bool {
    let Some(model) = agent.session_model() else { return true };
    if !matches!(&model.origin, Origin::Local { backend, .. } if backend == "strata") {
        return true;
    }
    let mut engines = std::mem::take(&mut local.engines);
    if engines.report.is_none() {
        detect(local, &mut engines).await;
    }
    refresh_live(&mut engines).await;
    let ok = ensure_strata_profile(agent, &mut engines, &model.id, quiet, reply).await;
    local.engines = engines;
    ok
}

async fn ensure_strata_profile(agent: &mut Agent, engines: &mut Engines, model: &str, quiet: bool, reply: &mut Reply) -> bool {
    let prefs = LocalPrefs::load();
    let profile = crate::engines_ops::effective_profile(&prefs, model, agent.role());
    let Some(report) = engines.report.as_ref() else { return true };
    let Some(config) = report.strata_install().and_then(|i| i.configs.iter().find(|c| c.model_name == model)).cloned() else { return true };
    let Some(live) = report.strata_live.iter().find(|l| l.model == model).cloned() else { return true };
    // The Strata Po installed: started with the profile's context and kept flags by Po itself, and
    // it writes no config copy to check against - restarting it at every session would be for
    // nothing (and would cut another session's answers).
    if live.port == po_local::install::PO_STRATA_PORT {
        return true;
    }
    let overrides = match crate::engines_ops::strata_start_overrides(&profile, prefs.game_mode) {
        Ok(overrides) => overrides,
        Err(why) => {
            reply.warn(why);
            return false;
        }
    };
    let named = agent.role().filter(|r| prefs.models.contains_key(&format!("{model}-{r}"))).map(str::to_owned);
    match strata::started_as(&config, &overrides, live.port) {
        Some(true) => {
            if !quiet {
                reply.accent(match &named {
                    Some(name) => t!("engines.profile.checked", name = name, model = model),
                    None => t!("engines.profile.checked_own", model = model),
                });
            }
            return true;
        }
        // Started by no Po: its start is unknown. Left alone when the profile asks nothing of it.
        None if !crate::roles::touches_start(&profile) => return true,
        _ => {}
    }
    if server_writing(live.port).await {
        reply.warn(t!("engines.switch.writing", model = model));
        return false;
    }
    reply.accent(match &named {
        Some(name) => t!("engines.profile.restarting", name = name, model = model),
        None => t!("engines.profile.restarting_own", model = model),
    });
    unregister_strata(agent, engines);
    match engines.strata_server.take() {
        Some(server) if server.port == live.port => server.stop().await,
        other => {
            engines.strata_server = other;
            crate::background::stop_server_on(live.port);
        }
    }
    // The port must be free again before the start.
    for _ in 0..100 {
        if po_local::supervisor::port_is_free(live.port) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    refresh_live(engines).await;
    let index = report_index(engines, model);
    start_strata(agent, engines, &index, &profile, prefs.game_mode, reply).await;
    refresh_live(engines).await;
    let port = engines.report.as_ref().and_then(|r| r.strata_live.iter().find(|l| l.model == model)).map(|l| l.port);
    let checked = port.and_then(|port| strata::started_as(&config, &overrides, port)) == Some(true);
    if checked {
        reply.accent(t!("engines.profile.applied", model = model));
    } else {
        reply.warn(t!("engines.profile.not_applied", model = model));
    }
    checked
}

/// The number `start_strata` takes for a model, from the list it picks in.
fn report_index(engines: &Engines, model: &str) -> String {
    engines
        .report
        .as_ref()
        .and_then(|r| r.strata_install())
        .and_then(|i| i.configs.iter().position(|c| c.model_name == model))
        .map(|i| (i + 1).to_string())
        .unwrap_or_else(|| model.to_owned())
}

/// Makes a Strata model reachable by the session (once).
pub(crate) async fn register_strata(agent: &mut Agent, engines: &mut Engines, model: &str, port: u16) {
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let already = agent.router().get(model).is_some_and(|m| matches!(&m.origin, Origin::Local { endpoint, .. } if endpoint.trim_end_matches('/') == base_url));
    if already {
        return;
    }
    // The window the server really serves (announcing more would overflow it), and what the model
    // reads: pictures refused to a model that sees them otherwise.
    let served = crate::config::served_model(&base_url, model).await;
    let context = served.as_ref().and_then(|m| m.context).unwrap_or(32_768);
    let (vision, video, audio) = served.as_ref().map_or((false, false, false), |m| (m.vision, m.video, m.audio));
    let spec = ModelSpec {
        id: model.to_owned(),
        display_name: format!("{model} (strata)"),
        origin: Origin::Local { backend: "strata".into(), endpoint: base_url.clone() },
        tier: crate::config::guess_tier(model),
        capabilities: Capabilities { tools: true, vision, video, audio, ..Default::default() },
        context_window: context,
        max_output_tokens: crate::config::output_budget(context),
        pricing: Pricing::FREE,
    };
    agent.router_mut().add_model(spec);
    agent.attach(model.to_owned(), Arc::new(OpenAiProvider::local("strata", base_url)));
    let profile = LocalPrefs::load().model(model);
    if !profile.is_empty() {
        agent.settings.model_defaults.insert(model.to_owned(), crate::engines_ops::session_defaults(&profile));
    }
    if engines.strata_server.as_ref().is_some_and(|s| s.port == port) {
        engines.strata_model = Some(model.to_owned());
    }
}

fn unregister_strata(agent: &mut Agent, engines: &mut Engines) {
    if let Some(model) = engines.strata_model.take() {
        agent.router_mut().remove_model(&model);
    }
}

pub(crate) async fn clean(kind: Kind, engines: &mut Engines, reply: &mut Reply) {
    match kind {
        Kind::Strata => {
            if let Some(server) = engines.strata_server.take() {
                server.stop().await;
            }
            let killed = po_local::strata::kill_orphaned_engines();
            refresh_live(engines).await;
            if killed > 0 {
                reply.accent(t!("engines.strata.cleaned", count = killed));
            } else {
                reply.dim(t!("engines.strata.nothing_to_clean"));
            }
        }
        Kind::Llama => {
            reply.dim(t!("chat.localui.no_managed_server"));
        }
    }
}

/// Whether the server on `port` is writing an answer now (`/slots`, llama.cpp and Strata): a
/// switch then waits, rather than cutting another session or Po Labs off mid-answer.
pub(crate) async fn server_writing(port: u16) -> bool {
    // Nothing listening (a server already stopped) is told by the connection refused, not by
    // the two seconds Windows takes to give up on a closed local port: a switch asks this of
    // every server it may stop.
    let Ok(client) = reqwest::Client::builder().connect_timeout(std::time::Duration::from_millis(300)).timeout(std::time::Duration::from_millis(1500)).build() else { return false };
    let Ok(response) = client.get(format!("http://127.0.0.1:{port}/slots")).send().await else { return false };
    response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v.as_array().map(|slots| slots.iter().any(|s| s["is_processing"].as_bool() == Some(true))))
        .unwrap_or(false)
}

pub(crate) async fn stop(kind: Kind, agent: &mut Agent, local: &mut LocalManager, engines: &mut Engines, reply: &mut Reply) {
    match kind {
        Kind::Llama => {
            if local.supervisor.as_ref().is_some_and(|s| s.running().is_some()) {
                reply.accent(local.deactivate(agent).await);
            } else if llama_state(local, agent) != t!("engines.state.stopped") {
                for port in outside_llama_ports(agent) {
                    crate::background::stop_server_on(port);
                    reply.accent(t!("engines.stop.outside_stopped", engine = "llama.cpp", port = port));
                }
            } else {
                reply.dim(t!("chat.localui.no_managed_server"));
            }
        }
        Kind::Strata => match engines.strata_server.take() {
            Some(server) => {
                let model = server.config.model_name.clone();
                unregister_strata(agent, engines);
                server.stop().await;
                refresh_live(engines).await;
                reply.accent(t!("engines.strata.stopped", model = model));
            }
            None => {
                refresh_live(engines).await;
                // The Strata Po installed: Po's own server, stopped for real.
                let po_port = po_local::install::PO_STRATA_PORT;
                let po_live = engines.report.as_ref().is_some_and(|r| r.strata_live.iter().any(|l| l.port == po_port));
                if po_live {
                    let model = engines.po_strata.clone().unwrap_or_else(|| format!("Strata :{po_port}"));
                    if stop_po_strata(agent, engines, reply).await {
                        reply.accent(t!("engines.strata.stopped", model = model));
                    }
                    refresh_live(engines).await;
                }
                let ports: Vec<u16> = engines.report.as_ref().map(|r| r.strata_live.iter().map(|l| l.port).filter(|p| *p != po_port).collect()).unwrap_or_default();
                if !ports.is_empty() {
                    // A Strata Po does not hold may be the user's production server: its model is
                    // unloaded (the memory freed), the server itself keeps running.
                    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(30)).build().unwrap_or_default();
                    for port in ports {
                        let _ = client.post(format!("http://127.0.0.1:{port}/v1/unload")).json(&serde_json::json!({})).send().await;
                        reply.accent(t!("engines.stop.outside_unloaded", engine = "Strata", port = port));
                    }
                    refresh_live(engines).await;
                } else if !po_live {
                    reply.dim(t!("engines.strata.none_running"));
                }
            }
        },
    }
}

/// A one-line summary for the settings panel: how many engines found, how many running.
pub fn summary(local: &LocalManager) -> String {
    let Some(report) = local.engines.report.as_ref() else { return t!("engines.panel.unknown").to_owned() };
    let found = usize::from(report.llama.located.is_some()) + usize::from(report.strata.install.is_some());
    let running = usize::from(local.supervisor.as_ref().is_some_and(|s| s.running().is_some())) + usize::from(!report.strata_live.is_empty());
    t!("engines.panel.value", found = found, running = running)
}

// ----------------------------------------------------------------------------------- menus

/// The menu of `/moteurs …`, when the command needs a choice.
pub async fn menu(cmd: &str, words: &[&str], agent: &Agent, local: &mut LocalManager) -> Option<Menu> {
    let mut engines = std::mem::take(&mut local.engines);
    let menu = build_menu(cmd, words, agent, local, &mut engines).await;
    local.engines = engines;
    menu
}

async fn build_menu(cmd: &str, words: &[&str], agent: &Agent, local: &mut LocalManager, engines: &mut Engines) -> Option<Menu> {
    match words {
        [] => {
            ensure(local, engines).await;
            Some(main_menu(cmd, agent, local, engines, None))
        }
        // Detecting again from the menu comes back to it, with the new findings.
        [again] if matches!(*again, "detecter" | "détecter" | "detect") => {
            detect(local, engines).await;
            Some(main_menu(cmd, agent, local, engines, Some(t!("engines.detected"))))
        }
        [worker] if matches!(*worker, "worker" | "second" | "renfort") => {
            ensure(local, engines).await;
            Some(crate::engines_ops::worker_menu(cmd, local, engines))
        }
        [engine] => {
            let kind = Kind::parse(engine)?;
            ensure(local, engines).await;
            Some(engine_menu(cmd, kind, agent, local, engines, None))
        }
        [engine, again] if matches!(*again, "detecter" | "détecter" | "detect") => {
            let kind = Kind::parse(engine)?;
            detect(local, engines).await;
            Some(engine_menu(cmd, kind, agent, local, engines, Some(t!("engines.detected"))))
        }
        // Where it comes from, and its installation by Po: downloaded once this is chosen only.
        [engine, get] if matches!(*get, "obtenir" | "get") => {
            let kind = Kind::parse(engine)?;
            let word = kind.word();
            let mut items = vec![Item::show(t!("engines.menu.by_hand"), format!("{cmd} {word} where"))];
            if installs(kind) {
                let name = if kind == Kind::Llama { "llama-cpp" } else { "strata" };
                let release = crate::engines_survey::certified_release(name).map(|c| c.release).unwrap_or_default();
                let label = t!("engines.menu.install_now", engine = kind.name(), release = release);
                items.push(Item::run(label, format!("{cmd} {word} install")).detail(t!("engines.menu.install_hint")).then(format!("{cmd} {word}")));
            }
            Some(Menu::new(t!("engines.menu.install"), items).back(format!("{cmd} {word}")))
        }
        [engine, action] if Kind::parse(engine).is_some() && matches!(*action, "demarrer" | "démarrer" | "start") => {
            let kind = Kind::parse(engine)?;
            ensure(local, engines).await;
            let models: Vec<Item> = crate::engines_ops::all_models(local, engines.report.as_ref())
                .into_iter()
                .filter(|m| m.kind() == kind)
                .map(|m| Item::run(m.name(), format!("{cmd} start {}", m.name())))
                .collect();
            (!models.is_empty()).then(|| Menu::new(t!("engines.menu.pick_model"), models))
        }
        [verb, rest @ ..] if matches!(*verb, "demarrer" | "démarrer" | "start" | "info" | "infos" | "modele" | "modèle" | "model") => {
            ensure(local, engines).await;
            let (_, fragment) = game_word(rest);
            let models = crate::engines_ops::all_models(local, engines.report.as_ref());
            let found = crate::engines_ops::find(&models, &fragment);
            match found.as_slice() {
                // Several match: which one, with the arrows.
                [_, _, ..] => Some(Menu::new(
                    t!("engines.find.several", fragment = fragment),
                    found.iter().map(|m| Item::run(m.name(), format!("{cmd} {verb} {}{}", m.name(), if rest.last().is_some_and(|w| matches!(*w, "jeu" | "game")) { " game".to_owned() } else { String::new() })).detail(m.kind().name())).collect(),
                )),
                [one] if matches!(*verb, "modele" | "modèle" | "model") => {
                    let detail = model_detail(one, local, engines);
                    Some(crate::engines_ops::model_menu(cmd, one, detail))
                }
                _ => None,
            }
        }
        [verb, model, key] if matches!(*verb, "reglage" | "réglage" | "setting") && !matches!(*key, "defaut" | "défaut" | "default") => {
            ensure(local, engines).await;
            let models = crate::engines_ops::all_models(local, engines.report.as_ref());
            let found = crate::engines_ops::find(&models, model);
            crate::engines_ops::setting_menu(cmd, found.first()?, key)
        }
        [engine, action] if matches!(*action, "retirer" | "remove") => {
            let kind = Kind::parse(engine)?;
            let prefs = LocalPrefs::load();
            let folders = match kind {
                Kind::Llama => prefs.llama_models_dirs(),
                Kind::Strata => prefs.engine(prefs::STRATA).models_dirs,
            };
            (!folders.is_empty()).then(|| {
                Menu::new(
                    t!("engines.menu.remove_folder"),
                    folders.iter().enumerate().map(|(i, f)| Item::run(f, format!("{cmd} {} remove {}", kind.word(), i + 1))).collect(),
                )
            })
        }
        _ => None,
    }
}

/// A model's detail line, whichever its engine.
fn model_detail(model: &crate::engines_ops::Model, local: &LocalManager, engines: &Engines) -> String {
    match model {
        crate::engines_ops::Model::Llama(i, _) => local.catalog.get(*i).map(llama_model_detail).unwrap_or_default(),
        crate::engines_ops::Model::Strata(i, _) => engines
            .report
            .as_ref()
            .and_then(|r| Some((r, r.strata_install()?.configs.get(*i)?)))
            .map(|(r, c)| strata_model_detail(c, r))
            .unwrap_or_default(),
    }
}

fn main_menu(cmd: &str, agent: &Agent, local: &LocalManager, engines: &Engines, note: Option<&str>) -> Menu {
    let Some(report) = engines.report.as_ref() else { return Menu::new(t!("engines.title"), Vec::new()) };
    let mut items = Vec::new();
    for kind in Kind::ALL {
        let found = match kind {
            Kind::Llama => report.llama.located.is_some(),
            Kind::Strata => report.strata.install.is_some() || !report.strata_live.is_empty(),
        };
        let state = match kind {
            Kind::Llama => llama_state(local, agent),
            Kind::Strata => strata_state(report, engines),
        };
        let running = state != t!("engines.state.stopped");
        let by_po = match kind {
            Kind::Llama => local.supervisor.as_ref().is_some_and(|s| s.running().is_some()),
            Kind::Strata => engines.strata_server.is_some(),
        };
        // Short, to leave room for the location: the full state is in the engine's own menu.
        let short = match (running, by_po) {
            (false, _) => t!("engines.state.stopped"),
            (true, true) => t!("engines.short.po"),
            (true, false) => t!("engines.short.outside"),
        };
        let (label, detail) = if found {
            (format!("{} - {short}", kind.name()), engine_where(kind, report))
        } else {
            (format!("{} - {}", kind.name(), t!("engines.not_found")), t!("engines.short.missing_hint").to_owned())
        };
        items.push(Item::run(label, format!("{cmd} {}", kind.word())).detail(detail).current(running && kind == Kind::Strata));
    }
    if crate::engines_ops::worker_gpu(&local.hardware, &report.prefs).is_some() {
        items.push(Item::run(t!("engines.worker.title"), format!("{cmd} worker")).detail(crate::engines_ops::worker_state(engines)));
    }
    let game = report.prefs.game_mode;
    items.push(
        Item::run(t!("engines.game.label"), format!("{cmd} game {}", if game { "off" } else { "on" }))
            .detail(if game { t!("engines.game.on") } else { t!("engines.game.off") }),
    );
    items.push(Item::show(t!("engines.menu.advice"), format!("{cmd} advice")).detail(t!("engines.menu.advice_hint")));
    items.push(Item::show(t!("engines.menu.all"), format!("{cmd} status")));
    items.push(Item::run(t!("engines.menu.detect"), format!("{cmd} detect")));
    let base = hardware_line(&report.hardware);
    let note = match note {
        Some(n) => format!("{n} · {base}"),
        None => base,
    };
    Menu::new(t!("engines.title"), items).note(note)
}

/// Whether Po installs this engine by itself on this system.
fn installs(kind: Kind) -> bool {
    match kind {
        Kind::Llama => cfg!(windows),
        Kind::Strata => cfg!(any(windows, target_os = "linux")),
    }
}

fn engine_menu(cmd: &str, kind: Kind, agent: &Agent, local: &LocalManager, engines: &Engines, note: Option<&str>) -> Menu {
    let Some(report) = engines.report.as_ref() else { return Menu::new(kind.name(), Vec::new()) };
    let word = kind.word();
    let mut items = Vec::new();
    let found;
    match kind {
        Kind::Llama => {
            found = report.llama.located.is_some();
            for (_, entry) in llama_models(local).iter() {
                let active = local.active_model_id.as_deref() == Some(entry.label().as_str());
                items.push(Item::run(entry.label(), format!("{cmd} model {}", entry.label())).detail(with_profile(llama_model_detail(entry), &report.prefs, &entry.label())).current(active));
            }
            if local.supervisor.as_ref().is_some_and(|s| s.running().is_some()) || !outside_llama_ports(agent).is_empty() {
                items.push(Item::run(t!("engines.menu.stop"), format!("{cmd} {word} stop")));
            }
        }
        Kind::Strata => {
            found = report.strata.install.is_some();
            for config in report.strata_configs() {
                let serving = report.strata_live.iter().any(|l| l.model == config.model_name);
                items.push(Item::run(&config.model_name, format!("{cmd} model {}", config.model_name)).detail(with_profile(strata_model_detail(config, report), &report.prefs, &config.model_name)).current(serving));
            }
            if engines.strata_server.is_some() || !report.strata_live.is_empty() {
                items.push(Item::run(t!("engines.menu.stop"), format!("{cmd} {word} stop")));
            }
            if let Some(live) = report.strata_live.first() {
                if live.loaded {
                    items.push(Item::run(t!("engines.menu.unload"), "/server unload").detail(t!("engines.menu.unload_hint")));
                } else {
                    items.push(Item::run(t!("engines.menu.reload"), "/server load"));
                }
            }
        }
    }
    items.push(Item::show(t!("engines.menu.advice"), format!("{cmd} {word} advice")).detail(t!("engines.menu.advice_hint")));
    if !found {
        items.push(Item::run(t!("engines.menu.install"), format!("{cmd} {word} get")));
    }
    items.push(Item::fill(t!("engines.menu.folder"), format!("{cmd} {word} folder ")).detail(t!("engines.menu.folder_hint")));
    let searched = report.prefs.engine(kind.key()).search_dirs();
    if !searched.is_empty() {
        items.push(Item::run(t!("engines.menu.forget_folder"), format!("{cmd} {word} forget")).detail(t!("menu.count", n = searched.len())));
    }
    items.push(Item::fill(t!("engines.menu.exe"), format!("{cmd} {word} executable ")).detail(match kind {
        Kind::Llama => t!("engines.exe.llama"),
        Kind::Strata => t!("engines.exe.strata"),
    }));
    items.push(Item::fill(t!("engines.menu.models"), format!("{cmd} {word} models ")).detail(match kind {
        Kind::Llama => t!("engines.menu.models_hint_llama"),
        Kind::Strata => t!("engines.menu.models_hint_strata"),
    }));
    let folders = match kind {
        Kind::Llama => report.prefs.llama_models_dirs(),
        Kind::Strata => report.prefs.engine(prefs::STRATA).models_dirs,
    };
    if !folders.is_empty() {
        items.push(Item::run(t!("engines.menu.remove_folder"), format!("{cmd} {word} remove")).detail(t!("menu.count", n = folders.len())));
    }
    if report.has_choice(kind) {
        items.push(Item::run(t!("engines.menu.auto"), format!("{cmd} {word} auto")).detail(t!("engines.menu.auto_hint")));
    }
    let running = match kind {
        Kind::Llama => local.supervisor.as_ref().is_some_and(|s| s.running().is_some()),
        Kind::Strata => engines.strata_server.is_some() || !report.strata_live.is_empty(),
    };
    if running {
        items.push(Item::show(t!("engines.menu.log"), format!("{cmd} {word} log")));
    }
    items.push(Item::run(t!("engines.menu.detect"), format!("{cmd} {word} detect")));
    items.push(Item::show(t!("engines.menu.details"), format!("{cmd} {word} status")));

    let state = match kind {
        Kind::Llama => llama_state(local, agent),
        Kind::Strata => strata_state(report, engines),
    };
    let mut lines = Vec::new();
    if let Some(n) = note {
        lines.push(n.to_owned());
    }
    let mut warnings = Reply::default();
    choice_warnings(kind, report, &mut warnings);
    lines.extend(warnings.lines.into_iter().map(|(_, text)| text));
    lines.push(format!("{} · {state}", engine_where(kind, report)));
    let model_word = " model ".to_owned();
    if found && items.iter().all(|i| !matches!(&i.action, po_tui::menu::Action::Run(c) if c.contains(&model_word))) {
        lines.push(match kind {
            Kind::Llama => t!("engines.llama.no_models").to_owned(),
            Kind::Strata => t!("engines.strata.no_configs").to_owned(),
        });
    }
    Menu::new(kind.name(), items).note(lines.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_local::hardware::{Gpu, GpuBackend};

    /// A server already gone is not writing, and saying so does not cost the two seconds Windows
    /// takes to give up on a closed local port; one that answers is still read in full.
    #[tokio::test]
    async fn a_closed_port_is_told_quickly_and_a_busy_server_still_seen() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let started = std::time::Instant::now();
        assert!(!server_writing(closed).await);
        assert!(started.elapsed() < std::time::Duration::from_millis(1200), "{:?}", started.elapsed());

        // A fake llama.cpp whose one slot is busy (never the user's servers).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer).await;
            let body = r#"[{"id":0,"is_processing":true}]"#;
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        });
        assert!(server_writing(port).await);
    }

    fn report_with(llama_found: Option<std::path::PathBuf>, strata_install: Option<strata::Install>, live: Vec<strata::Live>) -> Report {
        let hardware = Hardware {
            gpus: vec![
                Gpu { name: "NVIDIA GeForce RTX 3070 Ti".into(), backend: GpuBackend::Cuda, vram_total_mib: 8192, vram_free_mib: 5777, index: Some(0) },
                Gpu { name: "NVIDIA GeForce RTX 4070 SUPER".into(), backend: GpuBackend::Cuda, vram_total_mib: 12_282, vram_free_mib: 471, index: Some(1) },
            ],
            ram_total_mib: 65_430,
            ram_free_mib: 6_000,
            cpu_threads: 24,
        };
        Report {
            prefs: LocalPrefs::default(),
            capacity: Capacity::of(&hardware),
            hardware,
            llama: llama::Detection { located: llama_found.map(|path| llama::Located { path, origin: llama::Origin::NextToModels }), ..Default::default() },
            llama_version: Some("0.5.0-dev (build 11342, commit f1cee9941)".into()),
            strata: strata::Detection { install: strata_install, ..Default::default() },
            strata_live: live,
        }
    }

    fn strata_install() -> strata::Install {
        strata::Install {
            dir: "D:\\AI\\Strata".into(),
            origin: strata::Origin::StrataSettings,
            python: Some("D:\\AI\\Strata\\.venv\\Scripts\\python.exe".into()),
            server: Some("D:\\AI\\Strata\\serve\\server.py".into()),
            version: Some("0.1.47".into()),
            product: Some("0.2.2".into()),
            configs: vec![strata::RunConfig {
                path: "D:\\AI\\Strata\\strata-iq3_xxs.json".into(),
                tag: "iq3_xxs".into(),
                model_name: "qwen3.8-flash-next-iq3_xxs".into(),
                port: 8080,
                model_files: vec!["D:\\AI\\Strata-data\\models\\IQ3_XXS\\Qwen3.8-Flash-Next-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf".into()],
                missing: vec![],
                shard1_bytes: 47_040_000_000,
                size_bytes: 75_840_000_000,
                quant: Some("IQ3_XXS".into()),
                gpus: vec![1],
                engine_exe: None,
                mtp: true,
                variant: None,
                po_launch: None,
            }],
            data_dir: None,
        }
    }

    fn live() -> strata::Live {
        strata::Live { port: 8080, model: "qwen3.8-flash-next-iq3_xxs".into(), loaded: true, engine: Some("0.1.47".into()), in_flight: 0 }
    }

    #[test]
    fn engine_words_are_read_in_any_spelling() {
        assert_eq!(Kind::parse("llama.cpp"), Some(Kind::Llama));
        assert_eq!(Kind::parse("LLAMA"), Some(Kind::Llama));
        assert_eq!(Kind::parse("Strata"), Some(Kind::Strata));
        assert_eq!(Kind::parse("ollama"), None);
    }

    #[test]
    fn a_strata_started_outside_po_is_said_so() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let report = report_with(None, Some(strata_install()), vec![live()]);
        let state = strata_state(&report, &Engines::default());
        // Other tests change the language at the same time: the checks hold in both.
        assert!(state.contains("Po") && state.contains("8080"), "{state}");
        assert!(state.contains("qwen3.8-flash-next-iq3_xxs"));
        let detail = strata_model_detail(&report.strata_configs()[0], &report);
        assert!(detail.contains("IQ3_XXS") && (detail.contains("en service") || detail.contains("serving")), "{detail}");
    }

    #[test]
    fn the_overview_names_both_engines_and_the_hardware() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let report = report_with(Some("D:\\AI\\llama-bin\\llama-server.exe".into()), Some(strata_install()), vec![live()]);
        let line = hardware_line(&report.hardware);
        assert!(line.contains("RTX 3070 Ti") && line.contains("RTX 4070 SUPER") && line.contains("64"), "{line}");
        let llama = engine_where(Kind::Llama, &report);
        assert!(llama.contains("llama-server.exe") && llama.contains("build 11342"), "{llama}");
        let strata = engine_where(Kind::Strata, &report);
        assert!(strata.contains("D:\\AI\\Strata") && strata.contains("0.1.47"), "{strata}");
        assert_eq!(engine_where(Kind::Llama, &report_with(None, None, vec![])), t!("engines.not_found"));
    }

    #[test]
    fn a_wrong_user_path_is_reported() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let mut report = report_with(None, None, vec![]);
        report.llama.bad_executable = Some("C:\\gone\\llama-server.exe".into());
        let mut reply = Reply::default();
        choice_warnings(Kind::Llama, &report, &mut reply);
        assert_eq!(reply.lines.len(), 1);
        assert!(reply.lines[0].1.contains("C:\\gone"));
    }

    #[test]
    fn install_help_never_offers_to_download_strata() {
        for lang in [po_i18n::Lang::Fr, po_i18n::Lang::En] {
            po_i18n::set_lang(lang);
            let report = report_with(None, None, vec![]);
            let mut reply = Reply::default();
            install_lines(Kind::Strata, &report, &mut reply);
            let text: String = reply.lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n");
            assert!(!text.contains("http"), "no link to download Strata: {text}");
            let mut reply = Reply::default();
            install_lines(Kind::Llama, &report, &mut reply);
            let text: String = reply.lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n");
            assert!(text.contains("github.com/ggml-org/llama.cpp/releases"), "{text}");
        }
    }

    #[test]
    fn a_model_is_picked_by_number_or_name() {
        let names = vec!["qwen3.8-flash-next-iq3_xxs".to_owned(), "qwen3.8-flash-next-iq2_xs".to_owned()];
        assert_eq!(pick(&names, "2", |s| s.clone()), Some(&names[1]));
        assert_eq!(pick(&names, "iq3_xxs", |s| s.clone()), Some(&names[0]));
        assert_eq!(pick(&names, "QWEN3.8-FLASH-NEXT-IQ2_XS", |s| s.clone()), Some(&names[1]));
        assert_eq!(pick(&names, "0", |s| s.clone()), None);
        assert_eq!(pick(&names, "9", |s| s.clone()), None);
        assert_eq!(pick(&names, "", |s| s.clone()), None);
    }

    #[test]
    fn the_executable_given_must_be_the_engine_s() {
        let dir = tempfile::tempdir().unwrap();
        let llama = dir.path().join(llama::exe_name());
        std::fs::write(&llama, "").unwrap();
        let other = dir.path().join("notepad.exe");
        std::fs::write(&other, "").unwrap();
        assert!(executable_ok(Kind::Llama, &llama));
        assert!(executable_ok(Kind::Llama, dir.path()), "a folder that holds it");
        assert!(!executable_ok(Kind::Llama, &other));
        assert!(!executable_ok(Kind::Strata, &other), "not a Strata install");
        assert!(!executable_ok(Kind::Llama, &dir.path().join("absent")));
    }

    fn test_agent() -> Agent {
        let dir = std::env::temp_dir();
        let router = po_router::Router::new(Vec::new(), po_router::BudgetMode::Balanced);
        let ctx = po_tools::ToolContext::new(po_tools::Workspace::new(&dir));
        Agent::new(router, po_tools::Registry::with_builtins(), ctx, "system", Arc::new(po_agent::ReadOnly))
    }

    fn runs(menu: &Menu) -> Vec<String> {
        menu.items
            .iter()
            .map(|i| match &i.action {
                po_tui::menu::Action::Run(c) | po_tui::menu::Action::Show(c) | po_tui::menu::Action::Fill(c) => c.clone(),
            })
            .collect()
    }

    #[test]
    fn the_main_menu_offers_both_engines_and_the_advice() {
        let agent = test_agent();
        let mut local = LocalManager::empty();
        let engines = Engines { report: Some(report_with(Some("D:\\AI\\llama-bin\\llama-server.exe".into()), Some(strata_install()), vec![live()])), ..Default::default() };
        let menu = main_menu("/moteurs", &agent, &local, &engines, None);
        let commands = runs(&menu);
        assert_eq!(commands[0], "/moteurs strata", "Strata first: it is the one running");
        assert_eq!(commands[1], "/moteurs llama");
        assert_eq!(menu.items.len(), 6, "two engines, game mode, advice, everything, detect again");
        assert!(commands.iter().any(|c| c.ends_with(" on") && (c.contains(" jeu ") || c.contains(" game "))), "game mode is off: the item turns it on");
        // Two cards: the second one is offered for a helper model.
        local.hardware = engines.report.as_ref().unwrap().hardware.clone();
        let menu = main_menu("/moteurs", &agent, &local, &engines, None);
        assert!(runs(&menu).contains(&"/moteurs worker".to_owned()));
        assert!(menu.items[0].current, "the menu opens on the engine running");
        assert!(menu.note.as_deref().unwrap().contains("4070 SUPER"));
    }

    #[test]
    fn strata_s_menu_lists_its_models_and_offers_to_stop_a_server_po_did_not_start() {
        let agent = test_agent();
        let local = LocalManager::empty();
        let engines = Engines { report: Some(report_with(None, Some(strata_install()), vec![live()])), ..Default::default() };
        let menu = engine_menu("/moteurs", Kind::Strata, &agent, &local, &engines, None);
        let commands = runs(&menu);
        assert!(commands[0].starts_with("/moteurs mod") && commands[0].ends_with(" qwen3.8-flash-next-iq3_xxs"), "a model opens its own menu: {commands:?}");
        assert!(menu.items[0].current, "the model being served is marked");
        assert!(commands.iter().any(|c| c.ends_with(" arreter") || c.ends_with(" stop")), "{commands:?}");
        assert!(!commands.iter().any(|c| c.contains(" get") || c.contains(" install")), "found: nothing to install");
        assert!(commands.iter().any(|c| c.contains("decharger") || c.contains("unload")), "freeing the card stays possible");
    }

    #[test]
    fn a_missing_llama_cpp_offers_where_to_get_it_and_its_folders() {
        let agent = test_agent();
        let local = LocalManager::empty();
        let engines = Engines { report: Some(report_with(None, None, vec![])), ..Default::default() };
        let menu = engine_menu("/engines", Kind::Llama, &agent, &local, &engines, None);
        let commands = runs(&menu);
        assert!(commands.iter().any(|c| c.ends_with(" get")), "{commands:?}");
        assert!(!commands.iter().any(|c| c.ends_with(" install")), "nothing is downloaded from here: {commands:?}");
        assert!(commands.iter().any(|c| c.contains(" executable ")), "the exact path can be given");
        assert!(menu.items.iter().any(|i| matches!(&i.action, po_tui::menu::Action::Fill(c) if c.ends_with(' '))), "free text ends in a space");
        assert!(!commands.iter().any(|c| c.ends_with(" auto")), "nothing to reset: no choice was made");
    }

    #[tokio::test]
    async fn a_strata_model_is_registered_once_and_removed_with_its_server() {
        let mut agent = test_agent();
        let mut engines = Engines::default();
        // Nothing answers on this port: the window falls back to the cautious value.
        register_strata(&mut agent, &mut engines, "fake-flash", 1).await;
        register_strata(&mut agent, &mut engines, "fake-flash", 1).await;
        let models: Vec<_> = agent.router().models().iter().filter(|m| m.id == "fake-flash").collect();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].context_window, 32_768);
        assert!(engines.strata_model.is_none(), "a server Po did not start is not Po's to remove");
        unregister_strata(&mut agent, &mut engines);
        assert!(agent.router().get("fake-flash").is_some());
    }
}

#[cfg(test)]
mod locate_tests {
    /// A folder holding llama-server is kept as one to search; one that does not, and a path that
    /// does not exist, are refused - and nothing is saved then.
    #[test]
    fn an_engine_is_located_only_where_it_is() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let prefs_file = dir.path().join("local.json");
        // SAFETY: tests that touch PO_LOCAL_PREFS hold PREFS_ENV.
        unsafe { std::env::set_var("PO_LOCAL_PREFS", &prefs_file) };
        let holds = dir.path().join("llama");
        std::fs::create_dir_all(holds.join("bin")).unwrap();
        std::fs::write(holds.join("bin").join(po_local::llama::exe_name()), b"").unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(super::locate("llama.cpp", &empty.display().to_string()).is_err());
        assert!(super::locate("llama.cpp", &dir.path().join("nowhere").display().to_string()).is_err());
        assert!(super::locate("ollama", &holds.display().to_string()).is_err());
        assert!(!prefs_file.exists(), "nothing saved for what was refused");
        super::locate("llama.cpp", &holds.display().to_string()).unwrap();
        let prefs = po_local::prefs::LocalPrefs::load();
        assert!(prefs.engine(po_local::prefs::LLAMA_CPP).search_dirs().iter().any(|d| d.contains("llama")));
        unsafe { std::env::remove_var("PO_LOCAL_PREFS") };
    }
}
