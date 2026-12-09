//! Optimizing a model's settings on this PC: Po tries how to place it (on every card, on one,
//! shared between them, with some experts on the processor) and the engine's settings (its batch,
//! its cache), measures each, keeps the best, and offers it as the model's own settings.
//!
//! Each setting is a real start of the model, then a short measure (writing and reading): a
//! setting that does not fit fails and is set aside, a heavier one of the same kind is not tried.
//! The state is kept for the screens (`po optimize`, the app's page), which follow it live.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use po_i18n::t;
use po_local::placement::Placement;
use po_local::plan::{LaunchPlan, PlanRequest};
use po_wire::{EngineCheck, OptimizeInfo, OptimizeStep, QualityScore};

/// What a run is asked for.
#[derive(Debug, Clone)]
pub struct Ask {
    pub model: String,
    /// The context to keep, in tokens.
    pub context: u32,
    /// Every kind of setting, not only the likely ones.
    pub full: bool,
    /// Keep reading pictures: every setting measured with them, then where they run is tried.
    pub vision: bool,
}

static STATE: Mutex<Option<OptimizeInfo>> = Mutex::new(None);
/// The name the run was asked under (a screen's, a session's), before it became the model's own.
static ASKED: Mutex<String> = Mutex::new(String::new());

fn asked() -> String {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn state() -> Option<OptimizeInfo> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn update(f: impl FnOnce(&mut OptimizeInfo)) {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f(s);
    }
    publish();
}

/// Replaces the run's state (a new run, its end), published like every change.
fn set_state(info: Option<OptimizeInfo>) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = info;
    publish();
}

// ---- A run seen from another process: the phone's service follows and stops a terminal's ----

/// Where the run of a process is published as it goes (its pid with it).
fn live_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("po").join("optimize-live.json"))
}

/// What another process asks the run it names to do: stop.
fn cancel_path() -> Option<std::path::PathBuf> {
    live_path().map(|p| p.with_extension("cancel"))
}

/// Writes this process's run where another one reads it (the service a phone asks, while the run
/// is a terminal's `po optimize`): seen live and stopped from there, not only once kept.
fn publish() {
    let (Some(path), Some(info)) = (live_path(), state()) else { return };
    let body = serde_json::json!({ "pid": std::process::id(), "state": info });
    let part = path.with_extension("json.part");
    if std::fs::write(&part, body.to_string()).is_ok() {
        let _ = std::fs::rename(&part, &path);
    }
}

/// The run of another live process, while it runs (none: no other, or it ended).
fn foreign_run() -> Option<(u32, OptimizeInfo)> {
    let text = std::fs::read_to_string(live_path()?).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pid = u32::try_from(value["pid"].as_u64()?).ok()?;
    let info: OptimizeInfo = serde_json::from_value(value["state"].clone()).ok()?;
    (pid != std::process::id() && info.running && po_tools::jobs::process_alive(pid)).then_some((pid, info))
}

/// The user asked to stop (an optimization, a check): here, or from another process.
fn stopped() -> bool {
    if CANCEL.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let Some(path) = cancel_path() else { return false };
    let asked = std::fs::read_to_string(&path).ok().and_then(|t| t.trim().parse::<u32>().ok());
    if asked == Some(std::process::id()) {
        let _ = std::fs::remove_file(&path);
        CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
        return true;
    }
    false
}

/// Stops the run of this process, else the one another process runs (a terminal's).
pub fn cancel() {
    if state().is_some_and(|s| s.running) {
        CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
    } else if let (Some((pid, _)), Some(path)) = (foreign_run(), cancel_path()) {
        let _ = std::fs::write(path, pid.to_string());
    }
}

/// One setting to try: what it is, the plan and the flags it starts with.
#[derive(Clone)]
struct Candidate {
    /// Where it reads pictures (`on`, `cpu`, a card), when the run keeps them.
    vision: Option<String>,
    label: String,
    plan: LaunchPlan,
    flags: Vec<(String, Option<String>)>,
    /// What is kept in the model's settings when it wins.
    placement: Option<String>,
    cache: Option<String>,
    tuned: String,
}

fn flags_text(flags: &[(String, Option<String>)]) -> String {
    flags.iter().map(|(f, v)| v.as_ref().map_or_else(|| f.clone(), |v| format!("{f} {v}"))).collect::<Vec<_>>().join(" ")
}

/// The settings worth trying for this model on this PC, the likely ones first.
fn candidates(info: &po_local::gguf::GgufInfo, hardware: &po_local::Hardware, ask: &Ask, vision: Option<(&str, &std::path::Path)>) -> Vec<Candidate> {
    // Each placement planned with the picture reader counted on the card that will hold it.
    let hw_for = |placement: &Placement| {
        let target = vision.and_then(|(v, _)| po_local::supervisor::vision_target(hardware, Some(v), placement));
        po_local::supervisor::hardware_for_vision(hardware, target, vision.map(|(_, r)| r))
    };
    let request = PlanRequest { desired_context: ask.context, ..Default::default() };
    let mut out = Vec::new();
    let base = po_local::plan::plan(info, &hw_for(&Placement::default()), &request);
    let cards: Vec<&po_local::Gpu> = hardware.gpus.iter().filter(|g| g.index.is_some()).collect();
    // 1. Po's own plan: where every other is compared from.
    out.push(Candidate { vision: None, label: t!("optimize.c.auto").to_owned(), plan: base.clone(), flags: Vec::new(), placement: None, cache: None, tuned: String::new() });
    // 2. Everything on the cards together, nothing on the processor (when the model has experts:
    //    with the experts of a few layers on the processor, then).
    if cards.len() >= 2 {
        let all = cards.iter().map(|g| g.index.unwrap_or(0).to_string()).collect::<Vec<_>>().join(",");
        if let Some(placement) = Placement::parse(&all) {
            let mut plan = po_local::plan::plan_placed(info, &hw_for(&placement), &request, &placement);
            plan.n_gpu_layers = info.block_count;
            plan.n_cpu_moe = 0;
            // What it forces over the plan of these cards is kept with it: applied, the next start
            // is the one measured (the plan alone would put some experts back on the processor).
            // A dense model has no experts to keep off the processor: only its layers.
            let forced = if info.expert_count > 0 { format!("-ngl {} --n-cpu-moe 0", info.block_count) } else { format!("-ngl {}", info.block_count) };
            out.push(Candidate { vision: None, label: t!("optimize.c.all_cards").to_owned(), plan: plan.clone(), flags: Vec::new(), placement: Some(all.clone()), cache: None, tuned: forced });
            if info.expert_count > 0 {
                for k in [1u32, 2, 4] {
                    let mut moe = plan.clone();
                    moe.n_cpu_moe = k;
                    out.push(Candidate {
                        vision: None,
                        label: t!("optimize.c.experts_cpu", n = k).to_owned(),
                        plan: moe,
                        flags: Vec::new(),
                        placement: Some(all.clone()),
                        cache: None,
                        tuned: format!("-ngl {} --n-cpu-moe {k}", info.block_count),
                    });
                }
            }
        }
    }
    // 3. On one card alone, each (the roomiest first).
    let mut single: Vec<&&po_local::Gpu> = cards.iter().collect();
    single.sort_by_key(|g| std::cmp::Reverse(g.vram_free_mib));
    for card in single.iter().take(if ask.full { 4 } else { 1 }) {
        let index = card.index.unwrap_or(0).to_string();
        if let Some(placement) = Placement::parse(&index) {
            let plan = po_local::plan::plan_placed(info, &hw_for(&placement), &request, &placement);
            let mut name = card.name.replace("NVIDIA ", "").replace("GeForce ", "");
            // Two cards of the same model: told apart by their number (a label names one try).
            if cards.iter().filter(|g| g.name == card.name).count() > 1 {
                name = format!("{name} #{index}");
            }
            // Too big for the card alone: the rest of its layers on the processor, and said so.
            let label = if plan.n_gpu_layers < info.block_count || plan.n_cpu_moe > 0 { t!("optimize.c.one_card_cpu", card = name) } else { t!("optimize.c.one_card", card = name) };
            out.push(Candidate { vision: None, label: label.to_owned(), plan, flags: Vec::new(), placement: Some(index), cache: None, tuned: String::new() });
        }
    }
    out
}

/// The engine's own settings tried on the best placement: its batch, its cache.
fn refinements(best: &Candidate, full: bool) -> Vec<Candidate> {
    let mut out = refinements_of(best, full);
    for c in &mut out {
        c.vision = best.vision.clone();
    }
    out
}

/// Where the pictures are read, tried on the best setting: on the processor, then alone on each
/// card (the rest of the model where its plan puts it).
fn vision_tries(best: &Candidate, hardware: &po_local::Hardware) -> Vec<Candidate> {
    let mut out = vec![Candidate { vision: Some("cpu".into()), label: t!("optimize.v.cpu", label = best.label.clone()).to_owned(), ..best.clone() }];
    for card in hardware.gpus.iter().filter_map(|g| g.index.map(|i| (i, g.name.replace("NVIDIA ", "").replace("GeForce ", "")))) {
        out.push(Candidate { vision: Some(card.0.to_string()), label: t!("optimize.v.card", label = best.label.clone(), card = format!("{} #{}", card.1, card.0)).to_owned(), ..best.clone() });
    }
    out
}

fn refinements_of(best: &Candidate, full: bool) -> Vec<Candidate> {
    let mut out = Vec::new();
    let sizes: &[&str] = if full { &["256", "512", "1024", "2048"] } else { &["512", "1024"] };
    for ub in sizes {
        let mut flags = best.flags.clone();
        flags.push(("-ub".into(), Some((*ub).into())));
        if *ub == "2048" {
            flags.push(("-b".into(), Some("2048".into())));
        }
        let tuned = [best.tuned.clone(), flags_text(&flags[best.flags.len()..])].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        out.push(Candidate { vision: None, label: format!("{} · -ub {ub}", best.label), plan: best.plan.clone(), flags, placement: best.placement.clone(), cache: best.cache.clone(), tuned });
    }
    // A full-precision cache: better answers on long contexts, when it fits.
    let mut f16 = best.plan.clone();
    f16.cache_type = po_local::plan::CacheType::F16;
    out.push(Candidate { vision: None, label: format!("{} · cache f16", best.label), plan: f16, flags: best.flags.clone(), placement: best.placement.clone(), cache: Some("f16".into()), tuned: best.tuned.clone() });
    out
}

/// The log of the llama-server started last (its port is not known when it failed).
fn newest_llama_log() -> Option<std::path::PathBuf> {
    std::fs::read_dir(std::env::temp_dir())
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("po-llama-"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

/// Starts a candidate and measures it: writing (two answers), reading (a 6k prompt); its answers
/// checked too when `probe` (the plainest setting, the last ones in the running).
async fn measure(binary: &std::path::Path, model: &std::path::Path, hardware: &po_local::Hardware, c: &Candidate, probe: bool) -> Result<((f64, f64), Option<QualityScore>), String> {
    let mut supervisor = po_local::Supervisor::with_binary(binary.to_path_buf());
    // The plan carries the placement (cards, layers, experts on the processor); the flags, the
    // rest; the pictures' reader, where this try puts it - as a start of the model will.
    let placement = c.placement.as_deref().and_then(Placement::parse).unwrap_or_default();
    let reader = c.vision.as_ref().and_then(|_| po_local::supervisor::mmproj_beside(model));
    let target = reader.as_ref().and_then(|_| po_local::supervisor::vision_target(hardware, c.vision.as_deref(), &placement));
    let planned = po_local::supervisor::hardware_for_vision(hardware, target, reader.as_deref());
    let mut env = c.plan.device_env(&planned);
    let mut overrides = c.flags.clone();
    if let (Some(target), Some(reader)) = (target, reader.as_deref()) {
        overrides.extend(po_local::supervisor::vision_args(target, reader, &mut env, hardware));
    }
    supervisor.set_env(env);
    let options = po_local::supervisor::LaunchOptions { overrides, ..Default::default() };
    let started = supervisor.start_with(model, &c.plan, &options).await;
    let port = match started {
        Ok(port) => port,
        Err(e) => {
            let tail = newest_llama_log().map(|log| po_local::supervisor::log_tail(&log, 4).join(" | ")).unwrap_or_default();
            supervisor.stop().await;
            let lower = tail.to_lowercase();
            let too_big = ["out of memory", "failed to allocate", "failed to create context", "unable to allocate"].iter().any(|w| lower.contains(w));
            return Err(if too_big { t!("optimize.too_big").to_owned() } else { e.to_string() });
        }
    };
    let result = crate::bench::quick_measure(port).await;
    let quality = if probe && result.is_ok() { crate::quality::probe(port).await.ok() } else { None };
    // Started, then fell during the measure: its memory grows with the work (a cache too big).
    let fell = result.is_err() && po_local::supervisor::port_is_free(port);
    supervisor.stop().await;
    result.map(|m| (m, quality)).map_err(|e| if fell { t!("optimize.fell").to_owned() } else { e })
}

/// Of the settings ranked fastest first, the first whose answers are not worse than the plainest
/// setting's (`baseline`); one not checked counts as unknown and is passed over while a checked one
/// remains. None checked, or no baseline: the fastest.
///
/// `strict`: the settings that change the answers (routing, cache format). For those, one check
/// missing a question the plain setting answered is enough to pass them over: ROUTE_PRIOR missed
/// "rust" at 5 of its 6 checks over three optimizations (2026-12-08), one in two each time, and
/// the user wants a model never less right for its speed.
fn pick_by_quality(ranked: &[String], qualities: &[(String, QualityScore)], baseline: Option<&QualityScore>, strict: &dyn Fn(&str) -> bool) -> Option<String> {
    let quality = |label: &str| qualities.iter().rev().find(|(l, _)| l == label).map(|(_, q)| q);
    let Some(baseline) = baseline else { return ranked.first().cloned() };
    // One question missed may be chance; the same one missed at every check of a setting (two at
    // least) that the plain setting answered is not.
    let missed_each_time = |label: &str| {
        let checks: Vec<&QualityScore> = qualities.iter().filter(|(l, _)| l == label).map(|(_, q)| q).collect();
        let lost = |q: &QualityScore| q.missed.iter().any(|m| !baseline.missed.contains(m));
        if strict(label) {
            return checks.iter().any(|q| lost(q));
        }
        checks.len() >= 2 && checks[0].missed.iter().any(|m| !baseline.missed.contains(m) && checks.iter().all(|q| q.missed.contains(m)))
    };
    ranked
        .iter()
        .find(|l| quality(l).is_some_and(|q| !crate::quality::worse(q, baseline)) && !missed_each_time(l))
        .or_else(|| ranked.iter().find(|l| quality(l).is_none()))
        .or(ranked.first())
        .cloned()
}

/// A Strata model of this PC by the name a screen gives (its config's model name).
fn strata_model(wanted: &str, prefs: &po_local::prefs::LocalPrefs) -> Option<po_local::strata::RunConfig> {
    let detection = po_local::strata::detect(&crate::engines_ui::strata_choice(prefs), &po_local::strata::Places::system());
    detection.install?.configs.into_iter().find(|c| c.model_name.to_lowercase() == wanted)
}

/// Strata's own settings worth trying, the likely ones first. Strata places the model itself (its
/// experts in RAM, the rest on the cards): what changes is which cards, the engine that splits
/// every layer across them, the cache, the drafter.
fn strata_tries(hardware: &po_local::Hardware, full: bool) -> Vec<(String, Vec<String>)> {
    let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let mut out = vec![
        (t!("optimize.s.default").to_owned(), Vec::new()),
        (t!("optimize.s.no_split").to_owned(), words(&["--split-engine", "off"])),
        (t!("optimize.s.kv_q4").to_owned(), words(&["--kv", "q4_0"])),
        // Both drafters: which one a model starts with depends on it (DFlash2 for Qwen3.8, MTP for
        // Qwen4 with DFlash2 as an option since 0.2.29), the one it uses already measured again.
        (t!("optimize.s.mtp").to_owned(), words(&["--drafting", "mtp"])),
        (t!("optimize.s.dflash2").to_owned(), words(&["--drafting", "dflash2"])),
        // The expert cache re-balanced in the background while it writes, instead of between
        // windows: 95 % of the experts found on the card with it on the user's PC (2026-12-07).
        (t!("optimize.s.adapt_async").to_owned(), words(&["--set", "adapt-async=1"])),
        // What made the user's own Strata write ~87 t/s instead of ~60 (2026-12-08), off by default
        // in Strata since they change the experts a word goes through: it can repeat itself in long
        // sessions, and the user saw recurring spelling mistakes then. Their answers always checked.
        (t!("optimize.s.route_prior").to_owned(), words(&["--set", "STRATA_ROUTE_PRIOR=1.5"])),
        (t!("optimize.s.tail_skip").to_owned(), words(&["--set", "STRATA_ROUTE_TAIL_SKIP=7"])),
    ];
    let mut cards: Vec<&po_local::Gpu> = hardware.gpus.iter().filter(|g| g.index.is_some()).collect();
    cards.sort_by_key(|g| std::cmp::Reverse(g.vram_total_mib));
    if cards.len() >= 2
        && let Some(card) = cards.first()
    {
        let name = card.name.replace("NVIDIA ", "").replace("GeForce ", "");
        out.push((t!("optimize.s.one_card", card = name).to_owned(), vec!["--gpu".into(), card.index.unwrap_or(0).to_string()]));
    }
    if full {
        out.push((t!("optimize.s.no_draft").to_owned(), words(&["--drafting", "off"])));
        out.push((t!("optimize.s.kv_k8v4").to_owned(), words(&["--kv", "k8v4"])));
    }
    out
}

/// Whether a setting changes what the model answers (not only how fast): its answers are then
/// always checked, and it never wins unchecked.
fn changes_answers(flags: &[String]) -> bool {
    flags.iter().any(|f| f.starts_with("STRATA_ROUTE") || f == "--kv")
}

/// A setting measured: its name, its flags, its writing and reading speeds.
type Measured = (String, Vec<String>, (f64, f64));

/// Each setting with the average of its measures (a setting measured twice: both count).
fn averaged(measured: &[Measured]) -> Vec<Measured> {
    let mut out: Vec<(Measured, u32)> = Vec::new();
    for (label, flags, (w, r)) in measured {
        match out.iter_mut().find(|(o, _)| &o.0 == label) {
            Some((o, n)) => {
                o.2 = (o.2.0 + w, o.2.1 + r);
                *n += 1;
            }
            None => out.push(((label.clone(), flags.clone(), (*w, *r)), 1)),
        }
    }
    out.into_iter().map(|((l, f, (w, r)), n)| (l, f, (w / f64::from(n), r / f64::from(n)))).collect()
}

/// The settings that may win: averaged, without those that failed one of their starts.
fn eligible(measured: &[Measured], failed: &[String]) -> Vec<Measured> {
    averaged(measured).into_iter().filter(|m| !failed.contains(&m.0)).collect()
}

/// The memory free now, in MiB.
fn ram_free() -> u64 {
    po_local::Hardware::detect().ram_free_mib
}

/// After a stop, the memory comes back slowly (tens of GB for a Strata model): the next try waits
/// for it, or two models would be in memory at once. Two minutes at most.
async fn wait_for_ram(baseline: u64) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while ram_free() + 4096 < baseline && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// The optimization of a Strata model, with the Strata Po installed (never the user's own, which
/// may be serving): each try a start of the model on Po's port, a short measure, a stop.
async fn run_strata(ask: Ask, config: po_local::strata::RunConfig, hardware: po_local::Hardware) -> Result<(), String> {
    let program = po_local::install::active_strata().ok_or_else(|| t!("optimize.strata_needs_po").to_owned())?;
    let model = po_local::install::StrataModel::of(&config).ok_or_else(|| t!("engines.strata.missing").to_owned())?;
    let context_k = (ask.context / 1024).max(8);
    let port = po_local::install::PO_STRATA_PORT;
    let at_start = cards_used();
    let ram_at_start = ram_free();
    // Never over another process's hold (a load, a check) or a model serving there; a server left
    // empty (its model unloaded) is stopped.
    if crate::po_strata::busy().is_some() || !crate::engines_ui::free_idle_po_strata().await {
        return Err(t!("optimize.unload_first").to_owned());
    }
    // Held for the whole run, between two tries too (its port free then): every process of Po
    // reads it and starts nothing on it meanwhile.
    crate::po_strata::begin(&ask.model, crate::po_strata::OPTIMIZING);
    // Pictures tried when the model has its reader (the user's file beside it) or they were asked.
    let pictures = ask.vision || po_local::install::user_picture_reader(&model).is_some();
    let run = StrataRun { program, model, context_k, port, at_start, ram_at_start, pictures };
    let result = strata_tries_run(ask, &hardware, run).await;
    crate::po_strata::clear_if_mine();
    result
}

/// What every try of a Strata optimization starts with.
struct StrataRun {
    program: std::path::PathBuf,
    model: po_local::install::StrataModel,
    context_k: u32,
    port: u16,
    at_start: Vec<u64>,
    ram_at_start: u64,
    /// Where the pictures are read is tried on the best setting.
    pictures: bool,
}

/// What a try of where the pictures are read gave: writing and reading speeds, the picture's
/// seconds and whether it was read right.
type PictureTry = ((f64, f64), (f64, bool));

/// One start of the model with `flags` on Po's Strata: its speeds and a picture read, then stopped.
async fn strata_picture_try(run: &StrataRun, flags: &[String]) -> Result<PictureTry, String> {
    let launched = tokio::task::spawn_blocking({
        let (program, model, flags, context_k, port) = (run.program.clone(), run.model.clone(), flags.to_vec(), run.context_k, run.port);
        move || po_local::install::launch_strata(&program, &model, context_k, port, &flags)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    let outcome = match launched {
        Ok(_) => match crate::bench::quick_measure(run.port).await {
            Ok(m) => crate::quality::picture_probe(run.port).await.map(|p| (m, p)),
            Err(e) => Err(e),
        },
        Err(why) => Err(why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect()),
    };
    let _ = tokio::task::spawn_blocking({
        let (program, port) = (run.program.clone(), run.port);
        move || po_local::install::stop_strata(&program, port)
    })
    .await;
    wait_for_ram(run.ram_at_start).await;
    outcome
}

/// Of the places tried for the pictures, the one kept: read right, the text written at least
/// 90 % as fast as without pictures, the fastest text first, then the quickest picture. None:
/// pictures stay off.
fn pick_picture_place(text_write: f64, tried: &[(String, PictureTry)]) -> Option<usize> {
    let mut ok: Vec<usize> = (0..tried.len()).filter(|&i| tried[i].1.1.1 && tried[i].1.0.0 >= 0.9 * text_write).collect();
    ok.sort_by(|&a, &b| tried[b].1.0.0.total_cmp(&tried[a].1.0.0).then(tried[a].1.1.0.total_cmp(&tried[b].1.1.0)));
    ok.first().copied()
}

/// The tries of a Strata optimization, the Strata Po installed held meanwhile.
async fn strata_tries_run(ask: Ask, hardware: &po_local::Hardware, run: StrataRun) -> Result<(), String> {
    let StrataRun { ref program, ref model, context_k, port, ref at_start, ram_at_start, pictures } = run;
    let (program, model, at_start) = (program.clone(), model.clone(), at_start.clone());
    let mut tries: Vec<(String, Vec<String>, bool)> = strata_tries(hardware, ask.full).into_iter().map(|(l, f)| (l, f, false)).collect();
    let started = Instant::now();
    // The two best are measured again at the end: one start of Strata can be 25 % faster or slower
    // than the next with the same settings (2026-12-05: 54 then 73 t/s), and close settings
    // are told apart by their average only.
    set_state(Some(OptimizeInfo { model: ask.model.clone(), asked: asked(), running: true, total: tries.len() as u32 + 2, context: ask.context, strata: true, ..Default::default() }));
    let mut measured: Vec<Measured> = Vec::new();
    // Settings that failed one of their starts: out, whatever their other measure.
    let mut failed: Vec<String> = Vec::new();
    let (mut qualities, mut baseline): (Vec<(String, QualityScore)>, Option<QualityScore>) = (Vec::new(), None);
    let mut confirmed = false;
    while let Some((label, flags, again)) = (!tries.is_empty()).then(|| tries.remove(0)) {
        if stopped() {
            break;
        }
        if cards_taken(&at_start) {
            update(|s| s.error = Some(t!("optimize.cards_taken").to_owned()));
            CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
            break;
        }
        let shown = if again { t!("optimize.again", label = label.clone()).to_owned() } else { label.clone() };
        update(|s| {
            s.current = Some(shown.clone());
            s.elapsed_secs = started.elapsed().as_secs();
        });
        let launched = tokio::task::spawn_blocking({
            let (program, model, flags) = (program.clone(), model.clone(), flags.clone());
            move || po_local::install::launch_strata(&program, &model, context_k, port, &flags)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        // The plainest (Strata's own settings, the first) and the last ones in the running: their answers checked.
        let probe = measured.is_empty() && failed.is_empty() || again || changes_answers(&flags);
        // The plain setting is the first try only: another one never stands in for it.
        let first = !again && measured.is_empty() && failed.is_empty();
        let mut quality = None;
        let outcome = match launched {
            Ok(_) => {
                let m = crate::bench::quick_measure(port).await;
                if probe && m.is_ok() {
                    quality = crate::quality::probe(port).await.ok();
                }
                let fell = m.is_err() && po_local::supervisor::port_is_free(port);
                m.map_err(|e| if fell { t!("optimize.fell").to_owned() } else { e })
            }
            Err(why) => Err(why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect()),
        };
        let _ = tokio::task::spawn_blocking({
            let program = program.clone();
            move || po_local::install::stop_strata(&program, port)
        })
        .await;
        update(|s| s.current = Some(t!("optimize.freeing").to_owned()));
        wait_for_ram(ram_at_start).await;
        let settings = if flags.is_empty() { t!("optimize.s.default_detail").to_owned() } else { flags.join(" ") };
        match &outcome {
            Ok(m) => measured.push((label.clone(), flags.clone(), *m)),
            Err(_) => failed.push(label.clone()),
        }
        if let Some(q) = &quality {
            if first {
                baseline = Some(q.clone());
            }
            qualities.push((label.clone(), q.clone()));
        }
        let best = eligible(&measured, &failed).into_iter().max_by(|a, b| score(a.2).total_cmp(&score(b.2))).map(|b| b.0);
        update(|s| {
            let (write, read, error) = match &outcome {
                Ok((w, r)) => (Some(*w), Some(*r), None),
                Err(e) => (None, None, Some(e.clone())),
            };
            s.steps.push(OptimizeStep { label: shown.clone(), settings, write_tps: write, read_tps: read, error, best: false, quality: quality.clone() });
            for step in s.steps.iter_mut() {
                step.best = Some(&step.label) == best.as_ref();
            }
            s.done = s.steps.len() as u32;
            s.current = None;
            let per = started.elapsed().as_secs() / u64::from(s.done.max(1));
            s.elapsed_secs = started.elapsed().as_secs();
            s.eta_secs = per * u64::from(s.total.saturating_sub(s.done));
        });
        // Every setting measured once: the two best, once more.
        if tries.is_empty() && !confirmed {
            confirmed = true;
            let mut ranked = eligible(&measured, &failed);
            ranked.sort_by(|a, b| score(b.2).total_cmp(&score(a.2)));
            tries = ranked.into_iter().take(2).map(|(l, f, _)| (l, f, true)).collect();
            update(|s| s.total = s.done + tries.len() as u32);
        }
    }
    // The fastest whose answers are not worse than with Strata's own settings.
    let mut ranked = eligible(&measured, &failed);
    ranked.sort_by(|a, b| score(b.2).total_cmp(&score(a.2)));
    // One that changes the answers and could not be checked is out.
    ranked.retain(|m| !changes_answers(&m.1) || qualities.iter().any(|(l, _)| *l == m.0));
    let strict = |label: &str| ranked.iter().any(|m| m.0 == label && changes_answers(&m.1));
    let chosen = pick_by_quality(&ranked.iter().map(|m| m.0.clone()).collect::<Vec<_>>(), &qualities, baseline.as_ref(), &strict);
    let mut best = ranked.into_iter().find(|m| Some(&m.0) == chosen.as_ref());
    // Where the pictures are read, on the best setting: on the processor, on the model's card, on
    // a card it does not use. Kept when read right at little cost.
    let mut picture_place: Option<String> = None;
    if pictures
        && let Some((label, flags, (w, _))) = best.clone()
        && !stopped()
    {
        let mut tried: Vec<(String, PictureTry)> = Vec::new();
        let mut extras: Vec<Vec<String>> = Vec::new();
        // The processor, the model's card, and each card the model does not use (the reader alone
        // there, as the user's own Strata had it on the 3070 Ti).
        let mut places: Vec<(String, String, Vec<String>)> = vec![
            ("cpu".into(), t!("optimize.v.strata_cpu", label = label.clone()).to_owned(), vec!["--vision".into(), "cpu".into()]),
            ("gpu".into(), t!("optimize.v.strata_gpu", label = label.clone()).to_owned(), vec!["--vision".into(), "gpu".into()]),
        ];
        let engine_cards = po_local::install::strata_engine_cards(&model);
        if !engine_cards.is_empty() {
            for gpu in hardware.gpus.iter().filter(|g| g.index.is_some_and(|i| !engine_cards.contains(&i))) {
                let index = gpu.index.unwrap_or(0);
                let name = gpu.name.replace("NVIDIA ", "").replace("GeForce ", "");
                places.push((index.to_string(), t!("optimize.v.strata_spare", label = label.clone(), card = name).to_owned(), vec!["--vision-card".into(), index.to_string()]));
            }
        }
        for (place, shown, extra) in places {
            if stopped() || cards_taken(&at_start) {
                break;
            }
            update(|s| {
                s.current = Some(shown.clone());
                s.total = s.done + 1;
            });
            let mut try_flags = flags.clone();
            try_flags.extend(extra.iter().cloned());
            let outcome = strata_picture_try(&run, &try_flags).await;
            let (write, read, error, label_done) = match &outcome {
                Ok(((tw, tr), (secs, right))) => {
                    let secs = format!("{secs:.1}");
                    let said = if *right { t!("optimize.v.read_right", secs = secs).to_owned() } else { t!("optimize.v.read_wrong", secs = secs).to_owned() };
                    (Some(*tw), Some(*tr), None, format!("{shown} · {said}"))
                }
                Err(e) => (None, None, Some(e.clone()), shown.clone()),
            };
            update(|s| {
                s.steps.push(OptimizeStep { label: label_done, settings: try_flags.join(" "), write_tps: write, read_tps: read, error, best: false, quality: None });
                s.done = s.steps.len() as u32;
                s.current = None;
                s.elapsed_secs = started.elapsed().as_secs();
            });
            if let Ok(m) = outcome {
                tried.push((place.clone(), m));
                extras.push(extra);
            }
        }
        if let Some(i) = pick_picture_place(w, &tried) {
            let (place, ((tw, tr), _)) = tried[i].clone();
            let mut kept = flags.clone();
            kept.extend(extras[i].iter().cloned());
            best = Some((label, kept, (tw, tr)));
            picture_place = Some(place);
        }
    }
    let cancelled = stopped();
    update(|s| {
        s.running = false;
        s.current = None;
        s.cancelled = cancelled;
        s.elapsed_secs = started.elapsed().as_secs();
        s.eta_secs = 0;
        s.baseline_quality = baseline.clone();
        if let Some((label, flags, _)) = &best {
            s.best_label = Some(label.clone());
            s.best_tuned = flags.join(" ");
            s.best_placement = None;
            s.best_cache = None;
            s.best_vision = picture_place.clone();
            s.best_quality = qualities.iter().rev().find(|(l, _)| l == label).map(|(_, q)| q.clone());
            let kept = flags.join(" ");
            for step in s.steps.iter_mut() {
                step.best = step.settings == kept || (picture_place.is_none() && (step.label == *label || step.label == t!("optimize.again", label = label.clone())));
            }
        }
    });
    finish(true, best.as_ref().map(|b| b.2));
    if let Some((label, flags, (w, r))) = best {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let _ = crate::bench::add(po_wire::BenchInfo {
            id: format!("{}|optimise|{now}", ask.model),
            model: ask.model.clone(),
            label: t!("optimize.bench_label", label = label).to_owned(),
            engine: "Strata".into(),
            settings: flags.join(" "),
            machine: crate::machine_signature(),
            date: now,
            write_tps: Some(w),
            read_tps: Some(r),
            source: "po".into(),
            ..Default::default()
        });
    }
    Ok(())
}

/// Runs an optimization (in the background of the service, or in the terminal).
pub async fn run(mut ask: Ask) -> Result<(), String> {
    // One run at a time on the PC, whichever process holds it: both would start the model.
    if foreign_run().is_some() {
        return Err(t!("optimize.still_running").to_owned());
    }
    // No context asked: the one the model starts with.
    if ask.context == 0 {
        ask.context = model_context(&ask.model);
    }
    CANCEL.store(false, std::sync::atomic::Ordering::Relaxed);
    // A stop asked of an earlier run that ended before reading it: not this one's.
    if let Some(path) = cancel_path() {
        let _ = std::fs::remove_file(path);
    }
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = ask.model.clone();
    let prefs = po_local::prefs::LocalPrefs::load();
    // A Strata model (by its exact name): Strata's own settings, with the Strata Po installed.
    if let Some(config) = strata_model(&ask.model.to_lowercase(), &prefs) {
        if !crate::running::loaded_with(&[]).await.is_empty() {
            return Err(t!("optimize.unload_first").to_owned());
        }
        if prefs.game_mode || cards_used().iter().any(|used| *used > 2048) {
            return Err(t!("optimize.cards_busy").to_owned());
        }
        let ask = Ask { model: config.model_name.clone(), ..ask };
        return run_strata(ask, config, po_local::Hardware::detect()).await;
    }
    let located = po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs))
        .located
        .ok_or_else(|| t!("optimize.no_llama").to_owned())?;
    let hardware = po_local::Hardware::detect();
    let catalog = po_local::catalog::scan(&hardware, &PlanRequest::default());
    // The model as a screen names it: its label, its file's name, or a part of it.
    let wanted = ask.model.to_lowercase();
    let stem = |e: &&po_local::catalog::CatalogEntry| e.path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let entry = catalog
        .iter()
        .find(|e| e.label().to_lowercase() == wanted || stem(e) == wanted)
        .or_else(|| catalog.iter().find(|e| stem(e).contains(&wanted) || e.label().to_lowercase().contains(&wanted)))
        .ok_or_else(|| t!("optimize.no_model", model = ask.model.clone()).to_owned())?;
    // Known from now on by the name its starts read its settings under (`qwen3.5-9b` typed:
    // `Qwen3.5-9B-Q4_K_M`), so what is kept is used.
    let ask = Ask { model: entry.label().to_owned(), ..ask };
    if !crate::running::loaded_with(&[]).await.is_empty() {
        return Err(t!("optimize.unload_first").to_owned());
    }
    let at_start = cards_used();
    // A game (game mode on) or another program already on a card: nothing is tried.
    if prefs.game_mode || at_start.iter().any(|used| *used > 2048) {
        return Err(t!("optimize.cards_busy").to_owned());
    }
    // Pictures kept (asked, or the model already reads them: what it will start with is what is
    // measured), when it has its reader: every try loads them, where its settings put them.
    let reader = po_local::supervisor::mmproj_beside(&entry.path);
    let kept_vision = prefs.model(&ask.model).vision.clone();
    let seed = if ask.vision || kept_vision.is_some() { reader.as_ref().map(|_| kept_vision.clone().unwrap_or_else(|| "on".into())) } else { None };
    let vision = seed.is_some();
    let mut todo: Vec<(Candidate, bool)> = candidates(&entry.info, &hardware, &ask, seed.as_deref().zip(reader.as_deref()))
        .into_iter()
        .map(|mut c| {
            c.vision = seed.clone();
            (c, false)
        })
        .collect();
    let started = Instant::now();
    set_state(Some(OptimizeInfo {
        model: ask.model.clone(),
        asked: asked(),
        running: true,
        total: todo.len() as u32 + if ask.full { 5 } else { 3 } + 2,
        context: ask.context,
        ..Default::default()
    }));
    let mut done: Vec<(Candidate, Option<(f64, f64)>)> = Vec::new();
    let (mut qualities, mut baseline): (Vec<(String, QualityScore)>, Option<QualityScore>) = (Vec::new(), None);
    let mut refined = false;
    let mut vision_tried = !vision;
    let mut confirmed = false;
    while let Some((c, again)) = (!todo.is_empty()).then(|| todo.remove(0)) {
        if stopped() {
            break;
        }
        if cards_taken(&at_start) {
            update(|s| s.error = Some(t!("optimize.cards_taken").to_owned()));
            CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
            break;
        }
        // A heavier setting of a kind already too big is not tried.
        let shown = if again { t!("optimize.again", label = c.label.clone()).to_owned() } else { c.label.clone() };
        update(|s| {
            s.current = Some(shown.clone());
            s.elapsed_secs = started.elapsed().as_secs();
        });
        // The plainest (Po's own plan, the first) and the last ones in the running: answers checked.
        let outcome = measure(&located.path, &entry.path, &hardware, &c, done.is_empty() || again).await;
        let (write, read, error, quality) = match &outcome {
            Ok(((w, r), q)) => (Some(*w), Some(*r), None, q.clone()),
            Err(e) => (None, None, Some(e.clone()), None),
        };
        if let Some(q) = &quality {
            if done.is_empty() {
                baseline = Some(q.clone());
            }
            qualities.push((c.label.clone(), q.clone()));
        }
        let outcome = outcome.map(|(m, _)| m);
        let settings = [c.placement.clone().map(|p| format!("cartes {p}")), Some(format!("-ngl {}", c.plan.n_gpu_layers)), (c.plan.n_cpu_moe > 0).then(|| format!("--n-cpu-moe {}", c.plan.n_cpu_moe)), Some(format!("cache {}", c.plan.cache_type.flag_value())), (!c.flags.is_empty()).then(|| flags_text(&c.flags))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        done.push((c, outcome.ok()));
        let best = best_candidate(&done).map(|i| done[i].0.label.clone());
        update(|s| {
            s.steps.push(OptimizeStep { label: shown.clone(), settings, write_tps: write, read_tps: read, error, best: false, quality: quality.clone() });
            for step in s.steps.iter_mut() {
                step.best = Some(&step.label) == best.as_ref();
            }
            s.done = s.steps.len() as u32;
            s.current = None;
            let per = started.elapsed().as_secs() / u64::from(s.done.max(1));
            s.elapsed_secs = started.elapsed().as_secs();
            s.eta_secs = per * u64::from(s.total.saturating_sub(s.done));
        });
        // The placements measured: the engine's own settings, tried on the best of them.
        if todo.is_empty() && !refined {
            refined = true;
            if let Some(i) = best_candidate(&done) {
                todo = refinements(&done[i].0, ask.full).into_iter().map(|c| (c, false)).collect();
                update(|s| s.total = s.done + todo.len() as u32 + 2);
            }
        }
        // Everything measured once: the two best, once more (one start can be a quarter faster
        // or slower than the next), each judged by its average.
        // The engine's settings measured: where the pictures run, tried on the best.
        if todo.is_empty() && refined && !vision_tried {
            vision_tried = true;
            if let Some(i) = best_candidate(&done) {
                todo = vision_tries(&done[i].0, &hardware).into_iter().map(|c| (c, false)).collect();
                update(|s| s.total = s.done + todo.len() as u32 + 2);
            }
        }
        if todo.is_empty() && refined && vision_tried && !confirmed {
            confirmed = true;
            let ranked = ranked_candidates(&done);
            todo = ranked.into_iter().take(2).map(|i| (done[i].0.clone(), true)).collect();
            update(|s| s.total = s.done + todo.len() as u32);
        }
    }
    // The fastest whose answers are not worse than with Po's own plan.
    let ranked: Vec<usize> = ranked_candidates(&done);
    let chosen = pick_by_quality(&ranked.iter().map(|i| done[*i].0.label.clone()).collect::<Vec<_>>(), &qualities, baseline.as_ref(), &|_| false);
    let best = ranked.into_iter().find(|i| Some(&done[*i].0.label) == chosen.as_ref()).map(|i| (&done[i].0, averaged_of(&tries_of(&done), &done[i].0.label)));
    let cancelled = stopped();
    update(|s| {
        s.running = false;
        s.current = None;
        s.cancelled = cancelled;
        s.elapsed_secs = started.elapsed().as_secs();
        s.eta_secs = 0;
        s.baseline_quality = baseline.clone();
        if let Some((c, _)) = best {
            s.best_placement = c.placement.clone();
            s.best_cache = c.cache.clone();
            s.best_tuned = c.tuned.clone();
            s.best_vision = c.vision.clone();
            s.best_label = Some(c.label.clone());
            s.best_quality = qualities.iter().rev().find(|(l, _)| *l == c.label).map(|(_, q)| q.clone());
            let again = t!("optimize.again", label = c.label.clone()).to_owned();
            for step in s.steps.iter_mut() {
                step.best = step.label == c.label || step.label == again;
            }
        }
    });
    finish(false, best.as_ref().map(|b| b.1));
    if let Some((c, (w, r))) = best {
        // Kept with the other measures: the Bancs page shows it.
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let _ = crate::bench::add(po_wire::BenchInfo {
            id: format!("{}|optimise|{now}", ask.model),
            model: ask.model.clone(),
            label: t!("optimize.bench_label", label = c.label.clone()).to_owned(),
            engine: "llama.cpp".into(),
            settings: flags_text(&c.flags),
            machine: crate::machine_signature(),
            date: now,
            write_tps: Some(w),
            read_tps: Some(r),
            source: "po".into(),
            ..Default::default()
        });
    }
    Ok(())
}

/// A try: the setting's name, its measure (none: it failed).
type Try = (String, Option<(f64, f64)>);

fn tries_of(done: &[(Candidate, Option<(f64, f64)>)]) -> Vec<Try> {
    done.iter().map(|(c, m)| (c.label.clone(), *m)).collect()
}

/// The average of a setting's measures (a setting measured twice: both count).
fn averaged_of(tries: &[Try], label: &str) -> (f64, f64) {
    let all: Vec<(f64, f64)> = tries.iter().filter(|(l, _)| l == label).filter_map(|(_, m)| *m).collect();
    let n = all.len().max(1) as f64;
    (all.iter().map(|m| m.0).sum::<f64>() / n, all.iter().map(|m| m.1).sum::<f64>() / n)
}

/// The settings measured, best first by their average: the index of each one's first try. A
/// setting that failed one of its starts is out, whatever its other measure: it would fail at
/// random once kept (its memory too close to the edge).
fn rank(tries: &[Try]) -> Vec<usize> {
    let mut firsts: Vec<usize> = Vec::new();
    for (i, (label, m)) in tries.iter().enumerate() {
        let failed_once = tries.iter().any(|(l, m)| l == label && m.is_none());
        if m.is_some() && !failed_once && !firsts.iter().any(|&f| &tries[f].0 == label) {
            firsts.push(i);
        }
    }
    firsts.sort_by(|&a, &b| score(averaged_of(tries, &tries[b].0)).total_cmp(&score(averaged_of(tries, &tries[a].0))));
    firsts
}

fn ranked_candidates(done: &[(Candidate, Option<(f64, f64)>)]) -> Vec<usize> {
    rank(&tries_of(done))
}

fn best_candidate(done: &[(Candidate, Option<(f64, f64)>)]) -> Option<usize> {
    ranked_candidates(done).first().copied()
}

/// The memory used on each card now (no model of Po's on them between two tries).
fn cards_used() -> Vec<u64> {
    po_local::Hardware::detect().gpus.iter().map(|g| g.vram_total_mib.saturating_sub(g.vram_free_mib)).collect()
}

/// Another program took a card (a game, a render) since the start: its measures would be false,
/// and the tries would take its memory. Some leeway for the desktop.
fn cards_taken(at_start: &[u64]) -> bool {
    cards_used().iter().zip(at_start).any(|(now, start)| now.saturating_sub(*start) > 1024)
}

/// Writing counts most (an answer comes word by word), reading a third: a long prompt read twice
/// as fast is worth less than answers written a third faster.
fn score((write, read): (f64, f64)) -> f64 {
    write + read / 100.0
}

/// Every optimization kept on this PC, a line each: the model, its best, when, still true or not.
pub fn listing() -> Vec<String> {
    let machine = crate::machine_signature();
    let list = saved_all();
    if list.is_empty() {
        return vec![t!("optimize.none_kept").to_owned(), t!("optimize.usage").to_owned()];
    }
    let mut out = vec![t!("optimize.kept_title").to_owned()];
    for o in list {
        let speed = o.best_write_tps.map(|w| format!("{w:.0} t/s")).unwrap_or_default();
        let engine = if o.strata { "Strata" } else { "llama.cpp" };
        let mut flags = Vec::new();
        if o.applied {
            flags.push(t!("optimize.flag_applied").to_owned());
        }
        if o.machine != machine {
            flags.push(t!("optimize.flag_other_machine").to_owned());
        }
        out.push(format!("  {:<40} {} · {} · {speed} · {} {}", o.model, o.best_label.unwrap_or_default(), engine, o.date, flags.join(" ")));
    }
    out.push(t!("optimize.list_hint").to_owned());
    out
}

/// Where an optimization stands, in a few lines (a session's `/optimize`).
pub fn describe(s: &OptimizeInfo) -> Vec<String> {
    let mut out = vec![if s.saved {
        t!("optimize.state_saved", model = s.model.clone(), date = s.date.clone(), engine = s.engine_version.clone()).to_owned()
    } else if s.running {
        t!("optimize.state_running", model = s.model.clone(), done = s.done, total = s.total, eta = s.eta_secs / 60).to_owned()
    } else {
        t!("optimize.state_done", model = s.model.clone(), done = s.done).to_owned()
    }];
    // Said first: an optimization changes nothing until its best is kept.
    if !s.running && s.best_label.is_some() && !s.applied {
        out.push(t!("optimize.not_applied").to_owned());
    }
    // Numbered as `po optimize apply <model> <n>` takes them.
    for (i, step) in s.steps.iter().enumerate() {
        let n = i + 1;
        out.push(match (step.write_tps, &step.error) {
            (Some(w), _) => format!("{n:>3}. {}{:<40} {w:>5.0} t/s · {:>5.0} t/s{}", if step.best { "★ " } else { "  " }, step.label, step.read_tps.unwrap_or(0.0), step.quality.as_ref().map(|q| format!(" · {}", crate::quality::text(q))).unwrap_or_default()),
            (_, Some(e)) => format!("{n:>3}.   {:<40} {e}", step.label),
            _ => continue,
        });
    }
    if let Some(e) = &s.error {
        out.push(e.clone());
    }
    if let Some(q) = &s.best_quality {
        out.push(t!("optimize.quality_line", best = crate::quality::text(q), plain = s.baseline_quality.as_ref().map(crate::quality::text).unwrap_or_else(|| "-".into())).to_owned());
    }
    // A check counts for the build it was made on: another one since, said not optimized there.
    if let Some(check) = s.check.as_ref().filter(|c| s.engine_now.is_empty() || c.engine_label == s.engine_now) {
        out.extend(check_lines(s, check));
    } else if s.stale && !s.other_machine && !s.engine_now.is_empty() {
        out.push(t!("optimize.engine_changed", then = s.engine_label.clone(), now = s.engine_now.clone(), model = s.model.clone()).to_owned());
    } else if s.stale {
        out.push(t!("optimize.stale").to_owned());
    }
    if !s.running && s.best_label.is_some() && !s.applied {
        out.push(if s.saved { t!("optimize.apply_saved_hint", model = s.model.clone()).to_owned() } else { t!("optimize.apply_hint").to_owned() });
    }
    out
}

/// What a check on another engine build found, and what can be done about it.
pub fn check_lines(kept: &OptimizeInfo, check: &EngineCheck) -> Vec<String> {
    let speed = |w: Option<f64>| w.map(|w| format!("{w:.0} t/s")).unwrap_or_else(|| "-".into());
    let quality = |q: Option<&QualityScore>| q.map(crate::quality::text).unwrap_or_else(|| "-".into());
    let mut out = vec![t!(
        "optimize.check_result",
        engine = check.engine_label.clone(),
        then = kept.engine_label.clone(),
        write = speed(check.write_tps),
        was = speed(kept.best_write_tps),
        quality = quality(check.quality.as_ref()),
        was_quality = quality(kept.best_quality.as_ref())
    )
    .to_owned()];
    out.push(
        match check.verdict.as_str() {
            "faster" => t!("optimize.verdict.faster"),
            "slower" => t!("optimize.verdict.slower"),
            "worse" => t!("optimize.verdict.worse"),
            "failed" => t!("optimize.verdict.failed"),
            _ => t!("optimize.verdict.same"),
        }
        .to_owned(),
    );
    if let Some(e) = &check.error {
        out.push(format!("  {e}"));
    }
    if matches!(check.verdict.as_str(), "slower" | "worse" | "failed") {
        if kept.engine_back.is_some() {
            out.push(t!("optimize.back_hint", engine = kept.engine_label.clone(), model = kept.model.clone()).to_owned());
        }
        out.push(t!("optimize.again_hint", model = kept.model.clone()).to_owned());
    }
    out
}

// ---- Kept optimizations: what was measured, on which machine and engine, the best of it ----

fn store_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("po").join("optimizations.json"))
}

/// Every optimization kept on this PC, the latest first.
pub fn saved_all() -> Vec<OptimizeInfo> {
    let mut list = load_store().unwrap_or_default();
    list.sort_by(|a, b| b.date.cmp(&a.date));
    let prefs = po_local::prefs::LocalPrefs::load();
    for o in &mut list {
        o.applied = is_applied(o, &prefs);
    }
    list
}

/// The kept runs as written: none when there is no file yet; an error when it cannot be read or
/// understood (then never written over: what it holds would be lost).
fn load_store() -> Result<Vec<OptimizeInfo>, String> {
    let path = store_path().ok_or("no config folder")?;
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Written whole or not at all (another process reading it meanwhile never sees half a file).
fn save_all(list: &[OptimizeInfo]) -> Result<(), String> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = store_path().ok_or("no config folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Keeps a finished run: one per model, machine and engine (the latest replaces the former). A
/// file that cannot be read is set aside first (`.bad-<date>`), never silently replaced.
fn keep(run: &OptimizeInfo) {
    let mut list = match load_store() {
        Ok(list) => list,
        Err(why) => {
            tracing::warn!("kept optimizations unreadable, set aside: {why}");
            if let Some(path) = store_path() {
                let _ = std::fs::rename(&path, path.with_extension(format!("json.bad-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"))));
            }
            Vec::new()
        }
    };
    kept_with(&mut list, run);
    let _ = save_all(&list);
}

/// The run in memory, unless a newer run of its model was kept since by another process (a
/// terminal's `po optimize`): the newest is the one shown and applied. Ended runs say whether
/// they are applied from the model's settings now.
pub fn state_or_newer() -> Option<OptimizeInfo> {
    // A run of another process (a terminal's) while this one runs none: followed from here too.
    if !state().is_some_and(|s| s.running)
        && let Some((_, running)) = foreign_run()
    {
        return Some(running);
    }
    let mut s = state()?;
    if s.running {
        return Some(s);
    }
    if let Some(kept) = saved(&s.model)
        && kept.strata == s.strata
    {
        if kept.date > s.date {
            return Some(kept);
        }
        // The same run, kept: what depends on the engine used now is read again (an update since).
        s.engine_now = kept.engine_now;
        s.engine_back = kept.engine_back;
        s.stale = kept.stale;
        s.other_machine = kept.other_machine;
        s.check = kept.check;
    }
    s.applied = is_applied(&s, &po_local::prefs::LocalPrefs::load());
    Some(s)
}

fn kept_with(list: &mut Vec<OptimizeInfo>, run: &OptimizeInfo) {
    list.retain(|o| !(o.model == run.model && o.machine == run.machine && o.strata == run.strata));
    let mut kept = run.clone();
    kept.running = false;
    kept.current = None;
    kept.eta_secs = 0;
    kept.saved = false;
    kept.stale = false;
    list.insert(0, kept);
}

/// Of the runs kept, the one for `model` (its own name or the one asked) on `machine` first.
/// The best writing speed kept for `model` by an optimization run on this machine (none else):
/// read from the file alone, no engine asked.
pub fn kept_speed(all: &[OptimizeInfo], model: &str, machine: &str) -> Option<f64> {
    find_saved(all, model, machine).filter(|o| o.machine == machine).and_then(|o| o.best_write_tps)
}

fn find_saved<'a>(all: &'a [OptimizeInfo], model: &str, machine: &str) -> Option<&'a OptimizeInfo> {
    let wanted = model.to_lowercase();
    let mine = |o: &&OptimizeInfo| o.model.to_lowercase() == wanted || o.asked.to_lowercase() == wanted;
    all.iter().filter(mine).find(|o| o.machine == machine).or_else(|| all.iter().find(mine))
}

/// The engine build an optimization measures with now (a new build can change the best setting).
fn engine_version(strata: bool) -> String {
    if strata {
        return po_local::install::installs(po_local::install::STRATA).into_iter().find(|i| i.active).map(|i| i.receipt.release).unwrap_or_default();
    }
    let prefs = po_local::prefs::LocalPrefs::load();
    po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs))
        .located
        .and_then(|l| po_local::llama::version(&l.path, Duration::from_secs(5)))
        .unwrap_or_default()
}

/// The optimization kept for `model` on this PC (by its own name or the one it was asked under),
/// marked stale when measured on another machine or engine build than this one's now.
pub fn saved(model: &str) -> Option<OptimizeInfo> {
    let machine = crate::machine_signature();
    let all = saved_all();
    // This machine's first; another machine's (a changed card) only to say it must be redone.
    let found = find_saved(&all, model, &machine)?.clone();
    // An engine build that could not be read (now or then) is not known to differ.
    let now = engine_version(found.strata);
    let engine_changed = !found.engine_version.is_empty() && !now.is_empty() && found.engine_version != now;
    // Measured again on the build used now, and found as good: true again.
    let checked_fine = found.check.as_ref().is_some_and(|c| c.engine_version == now && matches!(c.verdict.as_str(), "same" | "faster"));
    let other_machine = found.machine != machine;
    let engine_back = if engine_changed { installed_folder(found.strata, &found.engine_version) } else { None };
    Some(OptimizeInfo {
        saved: true,
        stale: other_machine || (engine_changed && !checked_fine),
        other_machine,
        engine_label: engine_label(found.strata, &found.engine_version),
        engine_now: engine_label(found.strata, &now),
        engine_back,
        ..found
    })
}

/// An engine build said plainly: "llama.cpp build 12973" (from `1.1.0-dev (build 12973, commit
/// 59b716523)`), "Strata 0.2.27".
pub fn engine_label(strata: bool, version: &str) -> String {
    if version.is_empty() {
        return String::new();
    }
    if strata {
        return format!("Strata {}", version.trim_start_matches('v'));
    }
    match build_number(version) {
        Some(n) => format!("llama.cpp build {n}"),
        None => format!("llama.cpp {version}"),
    }
}

/// The build number in llama.cpp's version (`build 12973`) or in a folder of Po's (`b12973-cuda`,
/// `v1.1.0-b12774-cuda`).
fn build_number(text: &str) -> Option<u32> {
    if let Some(rest) = text.split("build ").nth(1) {
        return rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
    }
    text.split('-').find_map(|part| part.strip_prefix('b').and_then(|n| n.parse().ok()))
}

/// The folder of the version Po installed that reports `version`, unless it is the one used.
fn installed_folder(strata: bool, version: &str) -> Option<String> {
    let engine = if strata { po_local::install::STRATA } else { po_local::install::LLAMA };
    let wanted = if strata { None } else { Some(build_number(version)?) };
    po_local::install::installs(engine)
        .into_iter()
        .filter(|i| !i.active || (!strata && !uses_po_llama()))
        .find(|i| if strata { i.receipt.release == version.trim_start_matches('v') } else { build_number(&i.folder) == wanted })
        .map(|i| i.folder)
}

fn uses_po_llama() -> bool {
    po_local::prefs::LocalPrefs::load().engine(po_local::prefs::LLAMA_CPP).source.as_deref() == Some("po")
}

/// Goes back to the engine version `model` was optimized with (still installed by Po).
pub fn engine_back(model: &str) -> Result<String, String> {
    let s = saved(model).ok_or_else(|| t!("optimize.never", model = model).to_owned())?;
    let folder = s.engine_back.clone().ok_or_else(|| t!("optimize.no_back", engine = s.engine_label.clone()).to_owned())?;
    if s.strata {
        crate::engine_installs::use_strata_version(&folder)?;
    } else {
        po_local::install::use_version(po_local::install::LLAMA, &folder)?;
        crate::engine_installs::prefer_po(true);
    }
    Ok(t!("optimize.back_done", engine = s.engine_label, model = s.model).to_owned())
}

/// What a check on another build says, from its measure against the optimization's.
fn verdict(write: Option<f64>, quality: Option<&QualityScore>, kept: &OptimizeInfo, failed: bool) -> &'static str {
    if failed {
        return "failed";
    }
    if let (Some(q), Some(reference)) = (quality, kept.best_quality.as_ref())
        && crate::quality::worse(q, reference)
    {
        return "worse";
    }
    // One start of Strata can be a quarter faster or slower than the next with the same settings
    // (measured 2026-12-05): its band is wider than llama.cpp's, steadier.
    let band = if kept.strata { 0.2 } else { 0.1 };
    match (write, kept.best_write_tps) {
        (Some(w), Some(k)) if w < k * (1.0 - band) => "slower",
        (Some(w), Some(k)) if w > k * (1.0 + band) => "faster",
        _ => "same",
    }
}

/// Measures the kept best of `model` again with the engine build used now: its speed and its
/// answers, against what the optimization measured. In the background (the service, the phone).
pub fn start_check(model: &str) -> Result<(), String> {
    if state().is_some_and(|s| s.running) {
        return Err(t!("optimize.still_running").to_owned());
    }
    let kept = saved(model).ok_or_else(|| t!("optimize.never", model = model).to_owned())?;
    if kept.other_machine || kept.best_label.is_none() {
        return Err(t!("optimize.other_machine").to_owned());
    }
    let shown = t!("optimize.checking", engine = kept.engine_now.clone()).to_owned();
    CANCEL.store(false, std::sync::atomic::Ordering::Relaxed);
    set_state(Some(OptimizeInfo { running: true, saved: false, current: Some(shown), ..kept.clone() }));
    tokio::spawn(async move {
        let outcome = check(&kept).await;
        update(|s| {
            s.running = false;
            s.current = None;
            if let Err(e) = &outcome {
                s.error = Some(e.clone());
            }
        });
    });
    Ok(())
}

/// The check itself (the terminal's `po optimize check` waits for it).
pub async fn check(kept: &OptimizeInfo) -> Result<EngineCheck, String> {
    if !crate::running::loaded_with(&[]).await.is_empty() {
        return Err(t!("optimize.unload_first").to_owned());
    }
    let prefs = po_local::prefs::LocalPrefs::load();
    if prefs.game_mode || cards_used().iter().any(|used| *used > 2048) {
        return Err(t!("optimize.cards_busy").to_owned());
    }
    let version = engine_version(kept.strata);
    let measured = if kept.strata { check_strata(kept).await } else { check_llama(kept, &prefs).await };
    // Cancelled meanwhile: nothing is kept of it.
    if stopped() {
        update(|s| s.cancelled = true);
        return Err(t!("optimize.check_cancelled").to_owned());
    }
    let (write, read, quality, error) = match measured {
        Ok(((w, r), q)) => (Some(w), Some(r), q, None),
        Err(e) => (None, None, None, Some(e)),
    };
    let verdict = verdict(write, quality.as_ref(), kept, error.is_some());
    let check = EngineCheck {
        engine_label: engine_label(kept.strata, &version),
        engine_version: version,
        date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        write_tps: write,
        read_tps: read,
        quality,
        verdict: verdict.to_owned(),
        error,
    };
    // Kept with the optimization (its own measures, date and engine stay as they were).
    if let Ok(mut list) = load_store()
        && let Some(o) = list.iter_mut().find(|o| o.model == kept.model && o.machine == kept.machine && o.strata == kept.strata)
    {
        // On the very build it was optimized with, an optimization older than the answers check
        // gets its reference: a check on another build then compares them.
        if o.best_quality.is_none() && check.engine_version == o.engine_version && check.quality.is_some() {
            o.best_quality = check.quality.clone();
        }
        o.check = Some(check.clone());
        let _ = save_all(&list);
    }
    let label = t!("optimize.check_step", engine = check.engine_label.clone()).to_owned();
    let step = OptimizeStep { label, settings: kept.best_label.clone().unwrap_or_default(), write_tps: check.write_tps, read_tps: check.read_tps, error: check.error.clone(), best: false, quality: check.quality.clone() };
    update(|s| {
        s.steps.push(step);
        s.check = Some(check.clone());
        if let Some(fresh) = saved(&s.model) {
            s.stale = fresh.stale;
            s.engine_back = fresh.engine_back;
            s.engine_now = fresh.engine_now;
        }
    });
    Ok(check)
}

/// The kept best of a llama.cpp model started as a session would, measured and checked.
async fn check_llama(kept: &OptimizeInfo, prefs: &po_local::prefs::LocalPrefs) -> Result<((f64, f64), Option<QualityScore>), String> {
    let located = po_local::llama::detect(&po_local::llama::Choice::from_prefs(prefs), &po_local::llama::Env::system(prefs)).located.ok_or_else(|| t!("optimize.no_llama").to_owned())?;
    let hardware = po_local::Hardware::detect();
    let catalog = po_local::catalog::scan(&hardware, &PlanRequest::default());
    let entry = catalog.iter().find(|e| e.label() == kept.model).ok_or_else(|| t!("optimize.no_model", model = kept.model.clone()).to_owned())?;
    let profile = po_local::prefs::ModelProfile {
        context: Some(kept.context),
        placement: kept.best_placement.as_deref().and_then(Placement::parse),
        cache: kept.best_cache.clone(),
        tuned: (!kept.best_tuned.is_empty()).then(|| kept.best_tuned.clone()),
        vision: kept.best_vision.clone(),
        ..Default::default()
    };
    let (plan, pin, options) = po_local::supervisor::profile_launch(&entry.info, &entry.path, &hardware, &profile, false);
    let mut supervisor = po_local::Supervisor::with_binary(located.path.clone());
    supervisor.set_env(pin);
    let port = match supervisor.start_with(&entry.path, &plan, &options).await {
        Ok(port) => port,
        Err(e) => {
            supervisor.stop().await;
            return Err(e.to_string());
        }
    };
    let measured = if stopped() { Err(t!("optimize.check_cancelled").to_owned()) } else { crate::bench::quick_measure(port).await };
    // Its answers checked; no answer at all from the server is a failure of the check, not a
    // check skipped (it was taken for "same").
    let quality = match &measured {
        Ok(_) if !stopped() => Some(crate::quality::probe(port).await),
        _ => None,
    };
    supervisor.stop().await;
    match (measured, quality) {
        (Ok(m), Some(Ok(q))) => Ok((m, Some(q))),
        (Ok(_), Some(Err(e))) => Err(e),
        (Ok(m), None) => Ok((m, None)),
        (Err(e), _) => Err(e),
    }
}

/// The kept best of a Strata model on the Strata Po uses now, measured and checked.
async fn check_strata(kept: &OptimizeInfo) -> Result<((f64, f64), Option<QualityScore>), String> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let config = strata_model(&kept.model.to_lowercase(), &prefs).ok_or_else(|| t!("optimize.no_model", model = kept.model.clone()).to_owned())?;
    let program = po_local::install::active_strata().ok_or_else(|| t!("optimize.strata_needs_po").to_owned())?;
    let model = po_local::install::StrataModel::of(&config).ok_or_else(|| t!("engines.strata.missing").to_owned())?;
    let (context_k, port) = ((kept.context / 1024).max(8), po_local::install::PO_STRATA_PORT);
    // Po's Strata held by another process (a load, an optimization between two tries) or
    // serving: never taken over - its record and its server are theirs. A server left empty (its
    // model unloaded) is stopped first, its record with it.
    let idle_freed = crate::engines_ui::free_idle_po_strata().await;
    if crate::po_strata::read().is_some() || !idle_freed || !po_local::supervisor::port_is_free(port) {
        return Err(t!("optimize.unload_first").to_owned());
    }
    let flags: Vec<String> = kept.best_tuned.split_whitespace().map(str::to_owned).collect();
    crate::po_strata::begin(&kept.model, crate::po_strata::OPTIMIZING);
    let launched = tokio::task::spawn_blocking({
        let (program, model, flags) = (program.clone(), model.clone(), flags.clone());
        move || po_local::install::launch_strata(&program, &model, context_k, port, &flags)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    let outcome = match launched {
        Ok(_) if stopped() => Err(t!("optimize.check_cancelled").to_owned()),
        Ok(_) => match crate::bench::quick_measure(port).await {
            Ok(_) if stopped() => Err(t!("optimize.check_cancelled").to_owned()),
            Ok(m) => crate::quality::probe(port).await.map(|q| (m, Some(q))),
            Err(e) => Err(e),
        },
        Err(why) => Err(why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect()),
    };
    let _ = tokio::task::spawn_blocking(move || po_local::install::stop_strata(&program, port)).await;
    crate::po_strata::clear_if_mine();
    outcome
}

/// Whether the model's settings now are the run's best (read from them: changed by hand since,
/// the run is no longer applied).
fn is_applied(o: &OptimizeInfo, prefs: &po_local::prefs::LocalPrefs) -> bool {
    if o.best_label.is_none() {
        return false;
    }
    let p = prefs.model(&o.model);
    let tuned = (!o.best_tuned.is_empty()).then(|| o.best_tuned.clone());
    let same_cards = o.strata || (p.placement == o.best_placement.as_deref().and_then(Placement::parse) && p.cache == o.best_cache && (o.best_vision.is_none() || p.vision == o.best_vision));
    p.tuned == tuned && p.context == Some(o.context) && same_cards
}

/// Ends a run: its date, machine, engine build and best speeds written, then kept (a run stopped
/// before any setting was measured is not).
fn finish(strata: bool, best: Option<(f64, f64)>) {
    let machine = crate::machine_signature();
    let version = engine_version(strata);
    update(|s| {
        s.date = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        s.machine = machine;
        s.engine_label = engine_label(strata, &version);
        s.engine_now = s.engine_label.clone();
        s.engine_version = version;
        s.best_write_tps = best.map(|b| b.0);
        s.best_read_tps = best.map(|b| b.1);
    });
    // A run stopped or failed half-way is not kept: it would replace a complete one with what
    // it measured before stopping (perhaps while a game held a card).
    if let Some(s) = state()
        && s.best_label.is_some()
        && !s.cancelled
        && s.error.is_none()
    {
        keep(&s);
    }
}

/// Keeps the best setting found in the model's settings: its cards, its cache, its flags.
pub fn apply() -> Result<String, String> {
    let s = state().ok_or_else(|| t!("optimize.nothing").to_owned())?;
    if s.running {
        return Err(t!("optimize.still_running").to_owned());
    }
    apply_run(&s)
}

/// Keeps the best setting of the optimization kept for `model` (run earlier, Po restarted since).
pub fn apply_saved(model: &str) -> Result<String, String> {
    let s = saved(model).ok_or_else(|| t!("optimize.nothing").to_owned())?;
    if s.machine != crate::machine_signature() {
        return Err(t!("optimize.other_machine").to_owned());
    }
    apply_run(&s)
}

/// Makes the setting of measured step `n` (from 1, as `po optimize show` numbers them) the run's
/// best, its measures averaged: the user keeps another setting than the fastest (one that answers
/// better). Strata runs only: a llama.cpp step does not hold its cards and cache. What an engine
/// update's check measures again is then that setting, and it counts as applied once kept.
fn choose(o: &mut OptimizeInfo, n: usize) -> Result<(), String> {
    if !o.strata {
        return Err(t!("optimize.choose_strata_only").to_owned());
    }
    // A try of the run: its flags, or Strata's own settings (a check's step names the best instead).
    let default = t!("optimize.s.default_detail").to_owned();
    let step = o.steps.get(n.wrapping_sub(1)).filter(|s| s.write_tps.is_some() && (s.settings.starts_with("--") || s.settings == default)).cloned();
    let step = step.ok_or_else(|| t!("optimize.no_step", n = n).to_owned())?;
    let same: Vec<&OptimizeStep> = o.steps.iter().filter(|s| s.settings == step.settings && s.write_tps.is_some()).collect();
    let average = |f: fn(&OptimizeStep) -> Option<f64>| {
        let values: Vec<f64> = same.iter().filter_map(|s| f(s)).collect();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let label = same.first().map(|s| s.label.clone()).unwrap_or(step.label.clone());
    o.best_tuned = if step.settings == default { String::new() } else { step.settings.clone() };
    o.best_write_tps = average(|s| s.write_tps);
    o.best_read_tps = average(|s| s.read_tps);
    o.best_quality = same.iter().rev().find_map(|s| s.quality.clone());
    for s in o.steps.iter_mut() {
        s.best = s.settings == step.settings;
    }
    o.best_label = Some(label);
    // A check made for the former best says nothing of this one.
    o.check = None;
    Ok(())
}

/// `po optimize apply <model> <n>`: measured step `n` kept as the model's best, and applied.
pub fn apply_step(model: &str, n: usize) -> Result<String, String> {
    let mut list = load_store()?;
    let machine = crate::machine_signature();
    let o = list
        .iter_mut()
        .filter(|o| o.model.eq_ignore_ascii_case(model) && o.machine == machine)
        .max_by(|a, b| a.date.cmp(&b.date))
        .ok_or_else(|| t!("optimize.never", model = model).to_owned())?;
    choose(o, n)?;
    let chosen = o.clone();
    save_all(&list)?;
    if state().is_some_and(|s| s.model == chosen.model && s.date == chosen.date) {
        set_state(Some(chosen.clone()));
    }
    apply_run(&chosen)
}

fn apply_run(s: &OptimizeInfo) -> Result<String, String> {
    let label = s.best_label.clone().ok_or_else(|| t!("optimize.nothing").to_owned())?;
    let mut prefs = po_local::prefs::LocalPrefs::load();
    let profile = prefs.model_mut(&s.model);
    // A llama.cpp winner was measured with exactly these cards and this cache (none: the plan's
    // own): older ones, kept by hand or by an earlier optimization, would change what was measured.
    // A Strata winner holds all it changed in its flags: the user's cache and cards for their own
    // Strata stay.
    if !s.strata {
        profile.placement = s.best_placement.as_deref().and_then(Placement::parse);
        profile.cache = s.best_cache.clone();
        // Measured with pictures: where they run is kept (measured without: left as it was).
        if s.best_vision.is_some() {
            profile.vision = s.best_vision.clone();
        }
    }
    profile.context = Some(s.context);
    profile.tuned = (!s.best_tuned.is_empty()).then(|| s.best_tuned.clone());
    prefs.save().map_err(|e| e.to_string())?;
    update(|st| {
        if st.model == s.model {
            st.applied = true;
        }
    });
    Ok(t!("optimize.applied", label = label, model = s.model.clone()).to_owned())
}

/// Starts an optimization in the background (the service, for the phone).
pub fn start(ask: Ask) -> Result<(), String> {
    if state().is_some_and(|s| s.running) || foreign_run().is_some() {
        return Err(t!("optimize.still_running").to_owned());
    }
    // Running from now on: a screen reading it right after sees it started (finding the model
    // and the cards takes a few seconds before the first try).
    set_state(Some(OptimizeInfo { model: ask.model.clone(), asked: ask.model.clone(), running: true, context: ask.context, current: Some(t!("optimize.preparing").to_owned()), ..Default::default() }));
    tokio::spawn(async move {
        if let Err(e) = run(ask.clone()).await {
            set_state(Some(OptimizeInfo { asked: ask.model.clone(), model: ask.model, error: Some(e), ..Default::default() }));
        }
    });
    Ok(())
}

/// What a session's `/optimize <name>` starts: a model, or each model of a pack in turn, each at
/// the context asked or its own. Returns the models it will optimize.
pub fn start_named(name: &str, context: Option<u32>, full: bool, vision: bool) -> Result<Vec<String>, String> {
    let Some(pack) = find_pack(&po_agent::pack::Packs::load(), name) else {
        let context = context.unwrap_or_else(|| model_context(name));
        start(Ask { model: name.to_owned(), context, full, vision })?;
        return Ok(vec![name.to_owned()]);
    };
    let models: Vec<String> = pack.models.iter().map(|m| m.id.clone()).collect();
    let (first, rest) = models.split_first().ok_or_else(|| t!("optimize.pack_none").to_owned())?;
    start(Ask { model: first.clone(), context: context.unwrap_or_else(|| model_context(first)), full, vision })?;
    let rest = rest.to_vec();
    tokio::spawn(async move {
        for model in rest {
            // The one before, to its end (kept in STATE for the screens until the next starts).
            while state().is_some_and(|s| s.running) {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            if stopped() {
                break;
            }
            let ask = Ask { model: model.clone(), context: context.unwrap_or_else(|| model_context(&model)), full, vision };
            if start(ask).is_err() {
                break;
            }
        }
    });
    Ok(models)
}

/// `po optimize <model> [contexte] [complet]`: the same, in the terminal, its steps printed.
pub async fn command(argument: Option<&str>) -> Result<(), String> {
    let words: Vec<&str> = argument.unwrap_or("").split_whitespace().collect();
    // What was kept: every model optimized on this PC, one of them in full, or its best kept.
    match words.as_slice() {
        [] | ["list" | "liste"] => {
            for line in listing() {
                println!("{line}");
            }
            return Ok(());
        }
        ["show" | "voir", model] => {
            let s = saved(model).ok_or_else(|| t!("optimize.never", model = *model).to_owned())?;
            for line in describe(&s) {
                println!("{line}");
            }
            return Ok(());
        }
        ["apply" | "appliquer", model] => {
            println!("{}", apply_saved(model)?);
            return Ok(());
        }
        ["apply" | "appliquer", model, n] if n.parse::<usize>().is_ok() => {
            println!("{}", apply_step(model, n.parse().unwrap_or(0))?);
            return Ok(());
        }
        // The kept best measured again on the engine build used now (after an update).
        ["check" | "verifier" | "vérifier", model] => {
            let kept = saved(model).ok_or_else(|| t!("optimize.never", model = *model).to_owned())?;
            if kept.other_machine || kept.best_label.is_none() {
                return Err(t!("optimize.other_machine").to_owned());
            }
            println!("{}", t!("optimize.checking", engine = kept.engine_now.clone()));
            set_state(Some(OptimizeInfo { saved: false, ..kept.clone() }));
            let check = check(&kept).await?;
            for line in check_lines(&kept, &check) {
                println!("{line}");
            }
            return Ok(());
        }
        ["back" | "retour", model] => {
            println!("{}", engine_back(model)?);
            return Ok(());
        }
        _ => {}
    }
    let Some(first) = words.first().map(|w| (*w).to_owned()) else {
        return Err(t!("optimize.usage").to_owned());
    };
    let context = words.iter().skip(1).find_map(|w| w.strip_suffix('k').and_then(|k| k.parse::<u32>().ok()).map(|k| k * 1024));
    let full = words.iter().any(|w| matches!(*w, "full" | "complet" | "complete"));
    let vision = words.iter().any(|w| matches!(*w, "vision" | "images"));
    // A pack: each of its models in turn, as the pack starts it (its own context, its settings).
    let packs = po_agent::pack::Packs::load();
    let Some(pack) = find_pack(&packs, &first) else {
        let context = context.unwrap_or_else(|| model_context(&first));
        return optimize_one(Ask { model: first, context, full, vision }).await;
    };
    println!("{}", t!("optimize.pack_starting", name = pack.name.clone(), n = pack.models.len()));
    let mut failed = Vec::new();
    for model in pack.models.iter().map(|m| m.id.clone()) {
        if stopped() {
            break;
        }
        let context = context.unwrap_or_else(|| model_context(&model));
        if let Err(e) = optimize_one(Ask { model: model.clone(), context, full, vision }).await {
            println!("{}", t!("optimize.pack_model_failed", model = model.clone(), why = e));
            failed.push(model);
        }
    }
    if failed.len() == pack.models.len() {
        return Err(t!("optimize.pack_none").to_owned());
    }
    Ok(())
}

/// The pack a word names: its identifier (`pack:` before it or not), or its name.
fn find_pack(packs: &po_agent::pack::Packs, word: &str) -> Option<po_agent::pack::Pack> {
    packs.get(word).or_else(|| packs.packs.iter().find(|p| p.name.eq_ignore_ascii_case(word.trim()))).cloned()
}

/// The context a model is measured at when none is asked: the one it starts with (its settings',
/// else its Strata config's). Before, always 32k: a model kept at 128k was measured at a quarter
/// of it, its cache and its cards' room not those it runs with.
fn model_context(model: &str) -> u32 {
    let prefs = po_local::prefs::LocalPrefs::load();
    if let Some(context) = prefs.model(model).context {
        return context;
    }
    strata_model(&model.to_lowercase(), &prefs).map_or(32_768, |c| po_local::install::default_context_k(&c) * 1024)
}

/// One model optimized, its best offered to keep.
async fn optimize_one(ask: Ask) -> Result<(), String> {
    println!("{}", t!("optimize.starting", model = ask.model.clone()));
    let printer = tokio::spawn(async {
        let mut seen = 0usize;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let Some(s) = state() else { continue };
            for step in s.steps.iter().skip(seen) {
                match (step.write_tps, &step.error) {
                    (Some(w), _) => println!("  {:<40} {w:>5.0} t/s · lecture {:>5.0} t/s", step.label, step.read_tps.unwrap_or(0.0)),
                    (_, Some(e)) => println!("  {:<40} {e}", step.label),
                    _ => {}
                }
            }
            seen = s.steps.len();
            if !s.running {
                break;
            }
        }
    });
    run(ask).await?;
    let _ = printer.await;
    if let Some(s) = state()
        && let Some(label) = s.best_label
    {
        println!("{}", t!("optimize.best", label = label));
        // The user keeps it or not: asked when someone is at the terminal, never kept unasked.
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() {
            print!("{} ", t!("optimize.keep_ask"));
            let _ = std::io::Write::flush(&mut std::io::stdout());
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            if matches!(answer.trim().to_lowercase().as_str(), "o" | "oui" | "y" | "yes") {
                println!("{}", apply()?);
                return Ok(());
            }
        }
        println!("{}", t!("optimize.not_kept"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(right: u32, missed: &[&str]) -> QualityScore {
        QualityScore { right, total: 12, missed: missed.iter().map(|m| (*m).to_owned()).collect(), ..Default::default() }
    }

    #[test]
    fn the_fastest_setting_that_answers_as_right_is_kept() {
        let ranked: Vec<String> = ["cache q4_0", "experts 1", "plan"].iter().map(|s| (*s).to_owned()).collect();
        let base = q(11, &["a"]);
        // The fastest loses a fact of the long text: the next, checked and as right, wins.
        let qualities = vec![("plan".to_owned(), base.clone()), ("cache q4_0".to_owned(), q(11, &["needle-end"])), ("experts 1".to_owned(), q(11, &["b"]))];
        assert_eq!(pick_by_quality(&ranked, &qualities, Some(&base), &|_| false).as_deref(), Some("experts 1"));
        // As right: the fastest.
        let qualities = vec![("cache q4_0".to_owned(), q(10, &["a", "b"]))];
        assert_eq!(pick_by_quality(&ranked, &qualities, Some(&base), &|_| false).as_deref(), Some("cache q4_0"));
        // No baseline (it failed): the fastest.
        assert_eq!(pick_by_quality(&ranked, &[], None, &|_| false).as_deref(), Some("cache q4_0"));
        // One question missed once is chance; the same one at both checks, answered by the plain
        // setting, is a loss (ROUTE_PRIOR and "rust", 2026-12-08).
        let base = q(12, &[]);
        let once = vec![("cache q4_0".to_owned(), q(11, &["rust"])), ("cache q4_0".to_owned(), q(12, &[]))];
        assert_eq!(pick_by_quality(&ranked, &once, Some(&base), &|_| false).as_deref(), Some("cache q4_0"));
        let twice = vec![("cache q4_0".to_owned(), q(11, &["rust"])), ("cache q4_0".to_owned(), q(11, &["rust"])), ("experts 1".to_owned(), q(12, &[]))];
        assert_eq!(pick_by_quality(&ranked, &twice, Some(&base), &|_| false).as_deref(), Some("experts 1"));
        // A setting that changes the answers: one check missing it is enough.
        assert_eq!(pick_by_quality(&ranked, &once, Some(&base), &|l| l == "cache q4_0").as_deref(), Some("experts 1"));
        // A model's packs: found by identifier or name, else none (a model of that name).
        let packs = po_agent::pack::Packs { packs: vec![po_agent::pack::Pack { id: "qwen-family".into(), ..po_agent::pack::Pack::new("Qwen Family", vec![po_agent::pack::PackModel::local("a"), po_agent::pack::PackModel::local("b")]) }] };
        assert_eq!(find_pack(&packs, "qwen-family").map(|p| p.models.len()), Some(2));
        assert!(find_pack(&packs, "pack:qwen-family").is_some());
        assert!(find_pack(&packs, "qwen family").is_some());
        assert!(find_pack(&packs, "qwen3.8-flash-next-iq3_xxs").is_none());
    }

    #[test]
    fn an_engine_build_is_said_plainly() {
        assert_eq!(engine_label(false, "1.1.0-dev (build 12973, commit 59b716523)"), "llama.cpp build 12973");
        assert_eq!(engine_label(true, "0.2.27"), "Strata 0.2.27");
        assert_eq!(engine_label(false, ""), "");
        assert_eq!(build_number("b12973-cuda-13.5"), Some(12973));
        assert_eq!(build_number("v1.1.0-b12774-cuda-13.5"), Some(12774));
        assert_eq!(build_number("1.1.0-dev (build 13007, commit x)"), Some(13007));
    }

    #[test]
    fn a_check_on_a_new_build_says_slower_worse_or_the_same() {
        let kept = OptimizeInfo { best_write_tps: Some(60.0), best_quality: Some(q(11, &["a"])), ..Default::default() };
        assert_eq!(verdict(Some(58.0), Some(&q(11, &["a"])), &kept, false), "same");
        assert_eq!(verdict(Some(70.0), Some(&q(11, &["a"])), &kept, false), "faster");
        assert_eq!(verdict(Some(50.0), Some(&q(11, &["a"])), &kept, false), "slower");
        assert_eq!(verdict(Some(70.0), Some(&q(9, &["a", "b", "c"])), &kept, false), "worse");
        assert_eq!(verdict(None, None, &kept, true), "failed");
        // No reference of its answers (an older optimization): the speed alone.
        let old = OptimizeInfo { best_write_tps: Some(60.0), ..Default::default() };
        assert_eq!(verdict(Some(61.0), Some(&q(5, &[])), &old, false), "same");
    }

    #[test]
    fn a_setting_measured_twice_is_judged_by_its_average() {
        let m = |l: &str, w: f64| (l.to_owned(), Vec::new(), (w, 1000.0));
        // q4_0 lucky once (73), then 54: Strata's own settings, steady at 70, win.
        let measured = vec![m("strata", 70.0), m("q4_0", 73.0), m("q4_0", 54.0), m("strata", 70.0)];
        let ranked = averaged(&measured);
        assert_eq!(ranked.len(), 2, "one line per setting");
        let best = ranked.iter().max_by(|a, b| score(a.2).total_cmp(&score(b.2))).unwrap();
        assert_eq!(best.0, "strata");
        assert!((ranked.iter().find(|r| r.0 == "q4_0").unwrap().2.0 - 63.5).abs() < 1e-9);
    }

    #[test]
    fn an_optimization_is_kept_per_model_machine_and_engine_the_latest_replacing_the_former() {
        let run = |model: &str, machine: &str, strata: bool, date: &str| OptimizeInfo {
            model: model.into(),
            asked: model.to_lowercase(),
            machine: machine.into(),
            strata,
            date: date.into(),
            running: true,
            best_label: Some("all on the cards".into()),
            ..Default::default()
        };
        let mut list = Vec::new();
        kept_with(&mut list, &run("Qwen4-IQ3_S", "pc-a", false, "1"));
        kept_with(&mut list, &run("Qwen4-IQ3_S", "pc-a", true, "2"));
        kept_with(&mut list, &run("Gemma", "pc-a", false, "3"));
        kept_with(&mut list, &run("Qwen4-IQ3_S", "pc-a", false, "4"));
        assert_eq!(list.len(), 3, "the same model, machine and engine: replaced");
        assert!(list.iter().all(|o| !o.running), "kept as ended");
        let found = find_saved(&list, "qwen4-iq3_s", "pc-a").unwrap();
        assert_eq!(found.date, "4", "the latest, found by the name it was asked under too");
        // Another machine's run is found only when this one has none (to say: redo it).
        kept_with(&mut list, &run("Mistral", "pc-b", false, "5"));
        assert_eq!(find_saved(&list, "Mistral", "pc-a").unwrap().machine, "pc-b");
        assert!(find_saved(&list, "Unknown", "pc-a").is_none());
    }

    #[test]
    fn another_measured_setting_can_be_kept_as_the_best_its_measures_averaged() {
        po_i18n::set_lang(po_i18n::Lang::En);
        let step = |label: &str, settings: &str, w: f64, q: Option<QualityScore>| OptimizeStep { label: label.into(), settings: settings.into(), write_tps: Some(w), read_tps: Some(1000.0), quality: q, ..Default::default() };
        let mut o = OptimizeInfo {
            strata: true,
            best_label: Some("prior".into()),
            best_tuned: "--set STRATA_ROUTE_PRIOR=1.5".into(),
            check: Some(EngineCheck::default()),
            steps: vec![
                step("plain", t!("optimize.s.default_detail"), 54.0, Some(q(12, &[]))),
                step("prior", "--set STRATA_ROUTE_PRIOR=1.5", 95.0, Some(q(11, &["rust"]))),
                step("skip", "--set STRATA_ROUTE_TAIL_SKIP=7", 70.0, Some(q(12, &[]))),
                step("skip again", "--set STRATA_ROUTE_TAIL_SKIP=7", 72.0, Some(q(12, &[]))),
                step("check", "prior", 90.0, None),
            ],
            ..Default::default()
        };
        choose(&mut o, 4).unwrap();
        assert_eq!(o.best_label.as_deref(), Some("skip"));
        assert_eq!(o.best_tuned, "--set STRATA_ROUTE_TAIL_SKIP=7");
        assert_eq!(o.best_write_tps, Some(71.0));
        assert_eq!(o.best_quality, Some(q(12, &[])));
        assert!(o.check.is_none(), "a check of the former best says nothing of it");
        assert_eq!(o.steps.iter().filter(|s| s.best).count(), 2);
        choose(&mut o, 1).unwrap();
        assert_eq!(o.best_tuned, "", "Strata's own settings: no flag");
        assert!(choose(&mut o, 5).is_err(), "a check's step is not a setting");
        assert!(choose(&mut o, 9).is_err() && choose(&mut o, 0).is_err());
        assert!(choose(&mut OptimizeInfo { strata: false, ..o.clone() }, 2).is_err());
    }

    #[test]
    fn pictures_are_read_where_they_are_right_and_cost_the_text_least() {
        let t = |w: f64, secs: f64, right: bool| ((w, 1000.0), (secs, right));
        let tried = vec![("cpu".to_owned(), t(68.0, 6.0, true)), ("gpu".to_owned(), t(64.0, 1.0, true))];
        assert_eq!(pick_picture_place(70.0, &tried), Some(0), "the text first");
        let tried = vec![("cpu".to_owned(), t(68.0, 6.0, false)), ("gpu".to_owned(), t(64.0, 1.0, true))];
        assert_eq!(pick_picture_place(70.0, &tried), Some(1), "a wrong reading never");
        let tried = vec![("cpu".to_owned(), t(60.0, 6.0, true))];
        assert_eq!(pick_picture_place(70.0, &tried), None, "more than a tenth of the text's speed: off");
        let tried = vec![("cpu".to_owned(), t(68.0, 6.0, true)), ("gpu".to_owned(), t(68.0, 1.0, true))];
        assert_eq!(pick_picture_place(70.0, &tried), Some(1), "as fast: the quicker picture");
    }

    #[test]
    fn a_setting_that_failed_a_start_never_wins() {
        let t = |l: &str, w: Option<f64>| (l.to_owned(), w.map(|w| (w, 1000.0)));
        // "all on the cards" fastest once, then too big at its second start: out.
        let tries = vec![t("plan", Some(57.0)), t("all", Some(80.0)), t("big", None), t("plan", Some(58.0)), t("all", None)];
        let ranked = rank(&tries);
        assert_eq!(ranked.iter().map(|&i| tries[i].0.as_str()).collect::<Vec<_>>(), ["plan"]);
        // Strata's path: the same rule.
        let m = |l: &str, w: f64| (l.to_owned(), Vec::new(), (w, 1000.0));
        let best = eligible(&[m("strata", 66.0), m("q4_0", 73.0)], &["q4_0".to_owned()]);
        assert_eq!(best.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["strata"]);
    }
}
