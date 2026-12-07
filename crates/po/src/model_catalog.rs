//! The models this PC can run, each described in full (name, quantization, who quantized it,
//! engine, context, size, whether it fits), and a model loaded from the phone's cockpit with its
//! progress followed: the stage the engine's own log tells, the time it took last time.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use crate::local_ui::LocalManager;
use po_wire::{LoadProgress, ModelChoice};

use crate::engines_ops::Model;
use crate::engines_ui::Engines;

/// The models found on disk, kept a minute: reading every GGUF header takes seconds, and the sheet
/// is opened again and again.
static FOUND: Mutex<Option<(Instant, Vec<ModelChoice>)>> = Mutex::new(None);

/// Every model Po can start, from both its engines, the loaded ones and the user's default first.
/// The models on disk are looked for again at the next listing: one was just downloaded.
pub fn forget() {
    *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub async fn choices() -> Vec<ModelChoice> {
    let cached = FOUND.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(at, _)| at.elapsed().as_secs() < 60).map(|(_, list)| list.clone());
    let found = match cached {
        Some(list) => list,
        None => {
            let list = found().await;
            *FOUND.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), list.clone()));
            list
        }
    };
    let loaded = crate::running::loaded().await;
    let default = po_local::prefs::LocalPrefs::load().default_model;
    // The cards' memory free now: what a model started beside the loaded ones has.
    let free: Vec<u64> = if loaded.is_empty() { Vec::new() } else { po_local::hardware::Hardware::detect().gpus.iter().map(|g| g.vram_free_mib).collect() };
    let mut out: Vec<ModelChoice> = found
        .into_iter()
        .map(|choice| ModelChoice {
            loaded: loaded.iter().any(|m| m.id == choice.id),
            default: default.as_deref() == Some(choice.id.as_str()),
            ..choice
        })
        .collect();
    // What Po measured of each on this PC: its answers, and the optimization kept for it.
    let (kept, machine) = (crate::optimize::saved_all(), crate::machine_signature());
    let prefs = po_local::prefs::LocalPrefs::load();
    for m in out.iter_mut() {
        // The name the user gave it.
        let profile = prefs.model(&m.id);
        if let Some(name) = profile.name.filter(|n| !n.trim().is_empty()) {
            m.label = name;
        }
        m.favorite = profile.favorite == Some(true);
        m.fits_beside = !m.loaded && fits_beside(m.size_mib, &m.engine, &free, &loaded);
        m.optimized_writing = crate::optimize::kept_speed(&kept, &m.id, &machine).map(|v| v.round() as u32);
        if let Some(seen) = po_agent::experience::of(&m.id) {
            let median = |v: &[f64]| po_agent::experience::Measured::median(v);
            m.measured_writing = median(&seen.writing).map(|v| v.round() as u32);
            m.measured_reading = median(&seen.reading).map(|v| v.round() as u32);
            m.measured_first_ms = median(&seen.first_token).map(|v| (v * 1000.0).round() as u32);
            m.measured_answers = seen.answers as u32;
            m.measured_longest = seen.longest_prompt as u32;
        }
    }
    // Loaded first, then the default, then by name.
    out.sort_by(|a, b| b.loaded.cmp(&a.loaded).then(b.default.cmp(&a.default)).then(a.label.to_lowercase().cmp(&b.label.to_lowercase())).then(a.id.cmp(&b.id)));
    out
}

/// Where a GGUF model would run, from Po's own launch plan: all its layers on one card, spread
/// over several, part in the PC's memory, or not at all.
pub(crate) fn plan_fit(plan: &po_local::LaunchPlan) -> &'static str {
    if !plan.viable {
        "too_big"
    } else if (plan.block_count > 0 && plan.n_gpu_layers < plan.block_count) || plan.n_cpu_moe > 0 {
        "vram_ram"
    } else if plan.split.len() >= 2 {
        "vram_split"
    } else {
        "vram"
    }
}

/// Where a model of `size_mib` would run on these cards: its weights and some room for the
/// context (a fifth more) on the freest card, on all of them, or with the PC's memory.
pub(crate) fn size_fit(size_mib: u64, cards: &[u64]) -> &'static str {
    let needed = size_mib + size_mib / 5;
    if cards.iter().any(|free| *free >= needed) {
        "vram"
    } else if cards.len() >= 2 && cards.iter().sum::<u64>() >= needed {
        "vram_split"
    } else if size_mib > 0 {
        "vram_ram"
    } else {
        "vram"
    }
}

/// Whether a model of `size_mib` can start beside the models `loaded`, all on the cards (its
/// weights and a fifth more for its context, in the memory `free` now on one card or on several):
/// never part in the PC's memory beside another, and never a second model on a Strata (one
/// server serves one model).
pub(crate) fn fits_beside(size_mib: u64, engine: &str, free: &[u64], loaded: &[po_wire::LoadedModel]) -> bool {
    if loaded.is_empty() || size_mib == 0 {
        return false;
    }
    if engine.eq_ignore_ascii_case("strata") && loaded.iter().any(|m| m.engine.eq_ignore_ascii_case("strata")) {
        return false;
    }
    matches!(size_fit(size_mib, free), "vram" | "vram_split")
}

async fn found() -> Vec<ModelChoice> {
    let mut local = LocalManager::detect();
    // The cards' whole memory: a model is judged as if it ran alone (the one loaded now is
    // unloaded to start another).
    let cards: Vec<u64> = po_local::hardware::Hardware::detect().gpus.iter().map(|g| g.vram_total_mib).collect();
    let mut engines = Engines::default();
    crate::engines_ui::detect(&mut local, &mut engines).await;
    let mut out = Vec::new();
    for model in crate::engines_ops::all_models(&local, engines.report.as_ref()) {
        let id = model.name().to_owned();
        let choice = match &model {
            Model::Llama(index, label) => {
                let Some(entry) = local.catalog.get(*index) else { continue };
                let named = po_core::model_name::display_name(&entry.path.display().to_string());
                ModelChoice {
                    id: id.clone(),
                    label: po_tui::model_label(label),
                    quant: named.quant,
                    variant: named.variant,
                    origin: entry.info.quantized_by.clone().or(named.origin),
                    params: entry.info.size_label.clone(),
                    engine: "llama.cpp".into(),
                    context: entry.info.context_length,
                    size_mib: entry.info.file_size_bytes >> 20,
                    fits: Some(entry.plan.viable),
                    fit: Some(plan_fit(&entry.plan).to_owned()),
                    file: Some(entry.path.display().to_string()),
                    ..Default::default()
                }
            }
            Model::Strata(index, name) => {
                let Some(config) = engines.report.as_ref().and_then(|r| r.strata_install()).and_then(|i| i.configs.get(*index)) else { continue };
                let named = po_core::model_name::display_name(name);
                ModelChoice {
                    id: id.clone(),
                    label: po_tui::model_label(name),
                    quant: config.quant.clone().or(named.quant),
                    variant: named.variant,
                    origin: config.model_files.first().and_then(|f| origin_of_path(f)).or(named.origin),
                    engine: "strata".into(),
                    context: strata_context(&config.path),
                    size_mib: config.size_bytes >> 20,
                    fits: Some(config.missing.is_empty()),
                    fit: Some(size_fit(config.size_bytes >> 20, &cards).to_owned()),
                    file: config.model_files.first().map(|f| f.display().to_string()),
                    ..Default::default()
                }
            }
        };
        out.push(choice);
    }
    out
}

/// The context a Strata config gives its model (`--max-context` in its arguments), 0 if unsaid.
fn strata_context(config: &Path) -> u32 {
    let Some(json) = std::fs::read_to_string(config).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return 0 };
    let args: Vec<&str> = json["args"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    args.windows(2).find(|w| w[0] == "--max-context").and_then(|w| w[1].parse().ok()).unwrap_or(0)
}

/// Who published a file, from the folders it sits in (`…/ISTA-DASLab/…`, `…/unsloth_…`).
pub(crate) fn origin_of_path(path: &Path) -> Option<String> {
    // "GSQ-RCO" in a file's name is ISTA-DASLab's own quantization (Strata's recommended packs).
    const KNOWN: &[(&str, &str)] = &[("ista", "ISTA-DASLab"), ("daslab", "ISTA-DASLab"), ("gsq-rco", "ISTA-DASLab"), ("unsloth", "Unsloth"), ("bartowski", "bartowski"), ("gyro", "agentionai"), ("lmstudio", "LM Studio")];
    let text = path.display().to_string().to_lowercase();
    KNOWN.iter().find(|(key, _)| text.contains(key)).map(|(_, name)| (*name).to_owned())
}

// ----------------------------------------------------------------------------- loading

struct Job {
    model: String,
    pid: u32,
    started: Instant,
    since: SystemTime,
    since_ms: u64,
    expected_ms: Option<u64>,
    /// How it ended: `None` while it runs.
    ended: Option<Result<(), String>>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn times_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("po").join("load-times.json"))
}

fn times() -> std::collections::HashMap<String, u64> {
    times_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Remembers how long `model` took to load, blended with the times before.
fn remember_time(model: &str, ms: u64) {
    let mut all = times();
    let blended = all.get(model).map(|before| (before * 2 + ms) / 3).unwrap_or(ms);
    all.insert(model.to_owned(), blended);
    if let (Some(file), Ok(text)) = (times_file(), serde_json::to_string(&all)) {
        let _ = std::fs::write(file, text);
    }
}

/// Loads `model` (the user's default one if `None`) in the background, as `po load` does, from the
/// installed Po; `mode` `beside` keeps the models loaded, `replace` stops them first. What is
/// loading, to say.
pub fn start(model: Option<&str>, mode: Option<&str>, spawn: impl Fn(&[&str]) -> Result<u32, String>) -> Result<String, String> {
    let model = match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => m.to_owned(),
        None => po_local::prefs::LocalPrefs::load().default_model.ok_or_else(|| po_i18n::t!("service.no_default_model").to_owned())?,
    };
    // A pack: `po load` is given the pack (it keeps it for the new sessions); what loads, its
    // default model, is what the load is followed by.
    let asked = model.clone();
    let model = match asked.strip_prefix(po_agent::pack::PICK_PREFIX) {
        Some(id) => po_agent::pack::Packs::load().get(id).map(|p| p.default.clone()).ok_or_else(|| po_i18n::t!("pack.cmd.unknown", id = id).to_owned())?,
        None => asked.clone(),
    };
    let mut job = JOB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(running) = job.as_ref()
        && running.ended.is_none()
        && po_tools::jobs::process_alive(running.pid)
    {
        return Err(po_i18n::t!("service.already_loading", model = running.model.clone()));
    }
    let flag = match mode {
        Some("beside") => Some("--beside"),
        Some("replace") => Some("--replace"),
        Some(other) => return Err(format!("load mode {other}?")),
        None => None,
    };
    let mut args = vec!["load"];
    args.extend(flag);
    args.push(&asked);
    let pid = spawn(&args)?;
    let now = SystemTime::now();
    *job = Some(Job {
        expected_ms: times().get(&model).copied(),
        model: model.clone(),
        pid,
        started: Instant::now(),
        since: now,
        since_ms: now.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        ended: None,
    });
    Ok(model)
}

/// Where the load started from the phone is: its stage, the time it took last time, how it ended.
/// A load that ended is said once more (the cockpit shows it), then forgotten a minute later.
pub fn progress() -> Option<LoadProgress> {
    let mut guard = JOB.lock().unwrap_or_else(|e| e.into_inner());
    let job = guard.as_mut()?;
    if job.ended.is_none() && !po_tools::jobs::process_alive(job.pid) {
        // `po load` ends once the model answers, or on a failure.
        let served = po_local::background::BackgroundServerInfo::load().is_some_and(|info| info.model == job.model || info.started_at * 1000 >= job.since_ms);
        job.ended = Some(if served {
            remember_time(&job.model, job.started.elapsed().as_millis() as u64);
            Ok(())
        } else {
            Err(failure_line().unwrap_or_else(|| po_i18n::t!("chat.background.handed_out_failed").to_owned()))
        });
    }
    if job.ended.is_some() && job.started.elapsed().as_secs() > job.expected_ms.unwrap_or(0) / 1000 + 600 {
        *guard = None;
        return None;
    }
    Some(LoadProgress {
        model: job.model.clone(),
        label: po_tui::model_label(&job.model),
        stage: if job.ended.is_none() { stage(job.since) } else { String::new() },
        since_ms: job.since_ms,
        elapsed_ms: job.started.elapsed().as_millis() as u64,
        expected_ms: job.expected_ms,
        done: matches!(job.ended, Some(Ok(()))),
        error: match &job.ended {
            Some(Err(e)) => Some(e.clone()),
            _ => None,
        },
    })
}

/// What the engine's own log says now: the stage the terminal shows too.
fn stage(since: SystemTime) -> String {
    let mut logs: Vec<PathBuf> = Vec::new();
    let recent = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|m| m >= since);
    let temp = std::env::temp_dir();
    if let Ok(entries) = std::fs::read_dir(&temp) {
        logs.extend(entries.flatten().map(|e| e.path()).filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (name.starts_with("po-strata-") || name.starts_with("po-llama-")) && name.ends_with(".log")
        }));
    }
    if let Ok(ports) = std::fs::read_dir(po_local::strata::work_dir()) {
        for port in ports.flatten() {
            if let Ok(files) = std::fs::read_dir(port.path()) {
                logs.extend(files.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".engine.log")));
            }
        }
    }
    logs.retain(|p| recent(p));
    let tail: Vec<String> = logs.iter().flat_map(|log| po_local::supervisor::log_tail(log, 40)).collect();
    po_local::strata::progress(&tail)
        .or_else(|| po_local::supervisor::llama_progress(&tail))
        .unwrap_or_else(|| po_i18n::t!("engines.progress.starting").to_owned())
}

/// The last line `po load` wrote, when it failed.
fn failure_line() -> Option<String> {
    let log = crate::service::log_file("po-load.log")?;
    po_local::supervisor::log_tail(&log, 6).into_iter().rev().find(|l| !l.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_published_a_file_is_read_from_its_folders() {
        assert_eq!(origin_of_path(Path::new("D:/Models/strata/models/IQ3_S/ISTA-DASLab/q.gguf")).as_deref(), Some("ISTA-DASLab"));
        assert_eq!(origin_of_path(Path::new("D:/models/unsloth_Qwen3-8B/a.gguf")).as_deref(), Some("Unsloth"));
        assert_eq!(origin_of_path(Path::new("D:/models/a.gguf")), None);
        assert_eq!(origin_of_path(Path::new("D:/Models/strata/models/IQ3_XXS/Qwen3.8-Flash-Next-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf")).as_deref(), Some("ISTA-DASLab"));
    }
}

#[cfg(test)]
mod on_this_pc {
    /// Run by hand: `cargo test -p po model_catalog::on_this_pc -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn the_models_of_this_pc() {
        let t = std::time::Instant::now();
        for m in super::choices().await {
            println!("{} | {:?} | {:?} | {:?} | {:?} | {} | ctx {} | {} MiB | fits {:?} | loaded {} default {} beside {} fav {} | id {}", m.label, m.variant, m.quant, m.origin, m.params, m.engine, m.context, m.size_mib, m.fits, m.loaded, m.default, m.fits_beside, m.favorite, m.id);
        }
        println!("{} ms", t.elapsed().as_millis());
    }
}

#[cfg(test)]
mod fit_tests {
    /// A model starts beside others only on the cards' memory free now, never twice on a Strata.
    #[test]
    fn a_model_starts_beside_others_only_on_the_cards_free_now() {
        let llama = po_wire::LoadedModel { engine: "llama.cpp".into(), ..Default::default() };
        let strata = po_wire::LoadedModel { engine: "Strata".into(), ..Default::default() };
        // Nothing loaded: nothing to start beside.
        assert!(!super::fits_beside(4000, "llama.cpp", &[12000], &[]));
        assert!(super::fits_beside(4000, "llama.cpp", &[12000, 1000], std::slice::from_ref(&llama)));
        assert!(super::fits_beside(9000, "llama.cpp", &[6000, 6000], std::slice::from_ref(&llama)));
        assert!(!super::fits_beside(9000, "llama.cpp", &[3000, 3000], std::slice::from_ref(&llama)));
        // One Strata serves one model.
        assert!(!super::fits_beside(4000, "strata", &[24000], std::slice::from_ref(&strata)));
        assert!(super::fits_beside(4000, "strata", &[24000], std::slice::from_ref(&llama)));
    }

    /// A model's place by its size: one card, two, or the PC's memory too.
    #[test]
    fn a_model_is_placed_by_its_size() {
        let cards = [8_192, 12_288];
        assert_eq!(super::size_fit(6_000, &cards), "vram");
        assert_eq!(super::size_fit(14_000, &cards), "vram_split");
        assert_eq!(super::size_fit(30_000, &cards), "vram_ram");
        assert_eq!(super::size_fit(10_000, &[12_288]), "vram");
        assert_eq!(super::size_fit(11_000, &[12_288]), "vram_ram", "a fifth more for the context");
    }
}

#[cfg(test)]
mod real_fit {
    /// On this PC: where each model would run.
    #[tokio::test]
    #[ignore]
    async fn every_model_and_where_it_would_run() {
        po_agent::experience::set_machine(crate::machine_signature());
        eprintln!("  machine: {}", crate::machine_signature());
        for m in super::choices().await {
            eprintln!("  {:<10} {:>7} MiB  {:<11} {} [{}] {:?}", m.engine, m.size_mib, m.fit.clone().unwrap_or_default(), m.label, m.id, m.measured_writing);
        }
    }
}
