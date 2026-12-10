//! A Studio generation as it goes: `po studio run` follows ComfyUI's websocket (the node running,
//! a sampler's steps, the preview images) and writes where it stands to `live.json`, beside its
//! preview; the service reads it for the app. What is left is told from the steps' pace and from
//! the earlier runs of the same workflow, learned in `timings.json`.

use po_wire::{StudioLiveInfo, StudioStageInfo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

#[cfg(test)]
static TEST_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

fn dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(d) = TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(d);
    }
    dirs::config_dir().map(|d| d.join("po").join("video"))
}

fn live_path() -> Option<PathBuf> {
    dir().map(|d| d.join("live.json"))
}

fn preview_path() -> Option<PathBuf> {
    dir().map(|d| d.join("live-preview.img"))
}

fn timings_path() -> Option<PathBuf> {
    dir().map(|d| d.join("timings.json"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What `live.json` holds: the state, and who writes it when.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    info: StudioLiveInfo,
    pid: u32,
    written_ms: u64,
}

// ---- What earlier runs took ----

/// One pass of ComfyUI (a graph), as it went: before its first sampler, each sampler, after.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct PassTiming {
    before: f64,
    samplers: Vec<f64>,
    steps: Vec<u32>,
    after: f64,
    /// Pixels times frames: a larger video takes longer per step.
    work: f64,
}

impl PassTiming {
    fn total(&self) -> f64 {
        self.before + self.samplers.iter().sum::<f64>() + self.after
    }
}

/// The learned times: `start:` (engine paused, card free, ComfyUI up), a pass by its workflow
/// (`sound` for MMAudio's), `tail:` (ComfyUI freed, engine back).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Timings {
    start: Option<f64>,
    tail: Option<f64>,
    passes: HashMap<String, PassTiming>,
}

fn load_timings() -> Timings {
    timings_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_timings(t: &Timings) {
    if let Some(path) = timings_path() {
        let _ = std::fs::write(path, serde_json::to_string_pretty(t).unwrap_or_default());
    }
}

/// A time learned again: the new run weighs more than the old ones, never all.
fn blend(old: Option<f64>, new: f64) -> f64 {
    old.map_or(new, |o| o * 0.4 + new * 0.6)
}

// ---- The graph ----

/// What a node does, by its type: the stages the app shows; `other` is not shown.
pub fn kind_of(class: &str) -> &'static str {
    let c = class.to_lowercase();
    if c.contains("sampler") && !c.contains("select") {
        "sample"
    } else if c.contains("decode") {
        "decode"
    } else if c.starts_with("save") || c.contains("videocombine") {
        "save"
    } else if c.contains("loadimage") || c.contains("loadvideo") || c.contains("imagescale") || c.contains("clipvisionencode") {
        "image"
    } else if c.contains("textencode") {
        "text"
    } else if c.contains("loader") || c.starts_with("load") {
        "load"
    } else if c.contains("latent") || c.contains("imagetovideo") || c.contains("texttovideo") {
        "latent"
    } else {
        "other"
    }
}

#[derive(Debug, Clone)]
struct Node {
    id: String,
    title: String,
    kind: &'static str,
    /// Its depth in the graph: its place in the order it runs.
    depth: u32,
    /// The steps it is to take (a sampler), when the graph says.
    planned: u32,
    started: Option<Instant>,
    secs: Option<f64>,
    cached: bool,
}

/// The steps a sampler is to take, from its inputs (or the scheduler it reads).
fn planned_steps(id: &str, graph: &serde_json::Map<String, Value>) -> u32 {
    let inputs = graph.get(id).and_then(|n| n.get("inputs"));
    let int = |k: &str| inputs.and_then(|i| i.get(k)).and_then(Value::as_u64);
    if let Some(steps) = int("steps") {
        let end = int("end_at_step").unwrap_or(steps).min(steps);
        let start = int("start_at_step").unwrap_or(0);
        return end.saturating_sub(start) as u32;
    }
    // SamplerCustom(Advanced): the steps are the scheduler's.
    let linked = inputs.and_then(|i| i.get("sigmas")).and_then(Value::as_array).and_then(|l| l.first()).and_then(Value::as_str);
    linked.and_then(|s| graph.get(s)).and_then(|n| n.pointer("/inputs/steps")).and_then(Value::as_u64).unwrap_or(0) as u32
}

/// The nodes of an API graph, in the order they run (by depth, then by id).
fn nodes_of(graph: &Value, names: &HashMap<String, String>) -> Vec<Node> {
    let Some(map) = graph.as_object() else { return Vec::new() };
    fn depth(id: &str, map: &serde_json::Map<String, Value>, memo: &mut HashMap<String, u32>, guard: u32) -> u32 {
        if let Some(d) = memo.get(id) {
            return *d;
        }
        if guard > 256 {
            return 0;
        }
        let inputs = map.get(id).and_then(|n| n.get("inputs")).and_then(Value::as_object);
        let d = inputs
            .into_iter()
            .flat_map(|i| i.values())
            .filter_map(|v| v.as_array().filter(|a| a.len() == 2).and_then(|a| a[0].as_str()))
            .filter(|origin| map.contains_key(*origin))
            .map(|origin| depth(origin, map, memo, guard + 1) + 1)
            .max()
            .unwrap_or(0);
        memo.insert(id.to_owned(), d);
        d
    }
    let mut memo = HashMap::new();
    let mut out: Vec<Node> = map
        .iter()
        .map(|(id, node)| {
            let class = node.get("class_type").and_then(Value::as_str).unwrap_or("").to_owned();
            let title = node
                .pointer("/_meta/title")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| names.get(&class).cloned())
                .unwrap_or_else(|| class.clone());
            let kind = kind_of(&class);
            Node {
                id: id.clone(),
                planned: if kind == "sample" { planned_steps(id, map) } else { 0 },
                depth: depth(id, map, &mut memo, 0),
                title,
                kind,
                started: None,
                secs: None,
                cached: false,
            }
        })
        .collect();
    out.sort_by(|a, b| a.depth.cmp(&b.depth).then(a.id.parse::<u64>().unwrap_or(u64::MAX).cmp(&b.id.parse::<u64>().unwrap_or(u64::MAX))).then(a.id.cmp(&b.id)));
    out
}

/// The size of what a graph makes: pixels times frames, from its first node that says.
fn work_of(graph: &Value) -> f64 {
    graph
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|n| {
            let i = n.get("inputs")?;
            let w = i.get("width")?.as_f64()?;
            let h = i.get("height")?.as_f64()?;
            let frames = i.get("length").or_else(|| i.get("frames")).or_else(|| i.get("batch_size")).and_then(Value::as_f64).unwrap_or(1.0);
            Some(w * h * frames.max(1.0))
        })
        .fold(0.0, f64::max)
}

/// The stages the app shows: the nodes of one kind together, in the order they first run.
fn stages(nodes: &[Node], running: Option<&str>) -> Vec<StudioStageInfo> {
    let mut out: Vec<StudioStageInfo> = Vec::new();
    for node in nodes.iter().filter(|n| n.kind != "other") {
        let index = match out.iter().position(|s| s.kind == node.kind) {
            Some(i) => i,
            None => {
                out.push(StudioStageInfo { kind: node.kind.to_owned(), cached: true, ..Default::default() });
                out.len() - 1
            }
        };
        let stage = &mut out[index];
        stage.nodes += 1;
        let is_running = running == Some(node.id.as_str());
        if node.secs.is_some() {
            stage.finished += 1;
        }
        stage.cached &= node.cached;
        stage.secs += node.secs.or_else(|| node.started.filter(|_| is_running).map(|s| s.elapsed().as_secs_f64())).unwrap_or(0.0) as f32;
        if is_running {
            stage.state = "running".into();
        }
    }
    for stage in &mut out {
        if stage.state.is_empty() {
            stage.state = if stage.finished == stage.nodes { "done" } else if stage.finished > 0 { "running" } else { "waiting" }.into();
        }
        stage.cached &= stage.finished == stage.nodes;
    }
    out
}

// ---- The run being followed (in `po studio run`) ----

struct Pass {
    key: String,
    nodes: Vec<Node>,
    running: Option<String>,
    submitted: Instant,
    work: f64,
    /// The sampler whose steps are counted, its first step's time and number.
    sampler: Option<(String, Instant, u32)>,
    pace: Option<f64>,
    first_sampler: Option<Instant>,
    last_sampler_end: Option<Instant>,
}

struct Tracker {
    info: StudioLiveInfo,
    began: Instant,
    start_done: Option<Instant>,
    passes_done: u32,
    pass: Option<Pass>,
    /// The stages of the pass over, shown until the next begins.
    last_stages: Vec<StudioStageInfo>,
    timings: Timings,
    learned: Vec<(String, PassTiming)>,
    names: HashMap<String, String>,
    last_write: Option<Instant>,
    last_preview: Option<Instant>,
}

static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Tracker) -> R) -> Option<R> {
    let mut guard = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

/// ComfyUI's names of its node types (from the `object_info` kept by the last run).
fn display_names() -> HashMap<String, String> {
    let text = dir().and_then(|d| std::fs::read_to_string(d.join("comfy-object-info.json")).ok()).unwrap_or_default();
    let value: Value = serde_json::from_str(&text).unwrap_or_default();
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.get("display_name")?.as_str()?.to_owned())))
        .collect()
}

/// A generation begins: what it makes, and who follows it.
pub fn begin(spec: &crate::video::Spec) {
    let sound_only = spec.sound_only.is_some();
    let info = StudioLiveInfo {
        job: std::env::var(po_tools::jobs::JOB_MARK).ok(),
        workflow: if sound_only { "MMAudio".into() } else { spec.workflow.clone() },
        prompt: spec.prompt.clone(),
        phase: 1,
        pass: if sound_only { "sound" } else { "video" }.into(),
        with_sound: spec.sound.is_some() && !sound_only,
        ..Default::default()
    };
    if let Some(path) = preview_path() {
        let _ = std::fs::remove_file(path);
    }
    *TRACKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Tracker {
        info,
        began: Instant::now(),
        start_done: None,
        passes_done: 0,
        pass: None,
        last_stages: Vec::new(),
        timings: load_timings(),
        learned: Vec::new(),
        names: display_names(),
        last_write: None,
        last_preview: None,
    });
    write(true);
}

/// The run's phase (1-6, as `po studio run` says them).
pub fn phase(n: u8) {
    with(|t| {
        t.info.phase = n;
        if n >= 5 && t.start_done.is_none() {
            t.start_done = Some(Instant::now());
        }
    });
    write(true);
}

/// ComfyUI is given a graph: its nodes are followed from now.
pub fn graph(prompt: &Value, sound: bool) {
    with(|t| {
        if t.start_done.is_none() {
            t.start_done = Some(Instant::now());
        }
        if t.names.is_empty() {
            t.names = display_names();
        }
        let key = if sound { "sound".to_owned() } else { t.info.workflow.clone() };
        t.info.pass = if sound { "sound" } else { "video" }.into();
        t.info.node = None;
        t.info.node_kind = None;
        t.info.step = 0;
        t.info.steps = 0;
        t.info.secs_per_step = None;
        t.pass = Some(Pass {
            key,
            nodes: nodes_of(prompt, &t.names),
            running: None,
            submitted: Instant::now(),
            work: work_of(prompt),
            sampler: None,
            pace: None,
            first_sampler: None,
            last_sampler_end: None,
        });
    });
    write(true);
}

/// One message of ComfyUI's websocket (JSON).
pub fn event(message: &Value) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    let data = message.get("data").cloned().unwrap_or_default();
    let mut force = false;
    with(|t| {
        let Some(pass) = t.pass.as_mut() else { return };
        let now = Instant::now();
        match kind {
            "execution_cached" => {
                for id in data.get("nodes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    if let Some(n) = pass.nodes.iter_mut().find(|n| n.id == id) {
                        n.cached = true;
                        n.secs = Some(0.0);
                    }
                }
                force = true;
            }
            "executing" => {
                // The node before is over.
                if let Some(prev) = pass.running.take()
                    && let Some(n) = pass.nodes.iter_mut().find(|n| n.id == prev)
                {
                    n.secs = Some(n.started.map_or(0.0, |s| s.elapsed().as_secs_f64()));
                    if n.kind == "sample" {
                        pass.last_sampler_end = Some(now);
                    }
                }
                let id = data.get("node").and_then(Value::as_str).map(str::to_owned);
                t.info.step = 0;
                t.info.steps = 0;
                match id.and_then(|id| pass.nodes.iter_mut().find(|n| n.id == id)) {
                    Some(n) => {
                        n.started = Some(now);
                        if n.kind == "sample" && pass.first_sampler.is_none() {
                            pass.first_sampler = Some(now);
                        }
                        t.info.node = Some(n.title.clone());
                        t.info.node_kind = Some(n.kind.to_owned());
                        pass.running = Some(n.id.clone());
                    }
                    None => {
                        t.info.node = None;
                        t.info.node_kind = None;
                    }
                }
                force = true;
            }
            "progress" => {
                let value = data.get("value").and_then(Value::as_u64).unwrap_or(0) as u32;
                let max = data.get("max").and_then(Value::as_u64).unwrap_or(0) as u32;
                let node = data.get("node").and_then(Value::as_str).map(str::to_owned).or_else(|| pass.running.clone());
                t.info.step = value;
                t.info.steps = max;
                let is_sampler = node.as_ref().and_then(|id| pass.nodes.iter().find(|n| &n.id == id)).is_some_and(|n| n.kind == "sample");
                if is_sampler && let Some(id) = node {
                    if let Some(n) = pass.nodes.iter_mut().find(|n| n.id == id)
                        && n.planned == 0
                    {
                        n.planned = max;
                    }
                    match &pass.sampler {
                        Some((current, at, first)) if *current == id && value > *first => {
                            pass.pace = Some(at.elapsed().as_secs_f64() / f64::from(value - first));
                        }
                        Some((current, _, _)) if *current == id => {}
                        _ => pass.sampler = Some((id, now, value)),
                    }
                    t.info.secs_per_step = pass.pace.map(|p| p as f32);
                }
                // A step lands at each new value: written at once, at most twice a second.
                force = t.last_write.is_none_or(|w| w.elapsed().as_millis() >= 500);
            }
            "execution_error" => {
                let said = data.get("exception_message").and_then(Value::as_str).unwrap_or("error");
                let node = data.get("node_type").and_then(Value::as_str).unwrap_or("");
                t.info.error = Some(format!("{node}: {said}").trim_start_matches(": ").to_owned());
                force = true;
            }
            "execution_success" | "execution_interrupted" => {
                if let Some(prev) = pass.running.take()
                    && let Some(n) = pass.nodes.iter_mut().find(|n| n.id == prev)
                {
                    n.secs = Some(n.started.map_or(0.0, |s| s.elapsed().as_secs_f64()));
                    if n.kind == "sample" {
                        pass.last_sampler_end = Some(now);
                    }
                }
                t.info.node = None;
                t.info.node_kind = None;
                force = true;
            }
            _ => {}
        }
    });
    if force {
        write(true);
    }
}

/// The image of a binary message of ComfyUI's websocket: its event (1 a preview, 4 a preview
/// with its metadata first), its format or the metadata's length, then the image.
fn preview_bytes(frame: &[u8]) -> Option<&[u8]> {
    let head = |i: usize| frame.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let image = match head(0)? {
        1 => frame.get(8..)?,
        4 => frame.get(8 + head(4)? as usize..)?,
        _ => return None,
    };
    (!image.is_empty()).then_some(image)
}

/// A preview image of the generation, kept at most every second or so.
pub fn preview(frame: &[u8]) {
    let Some(image) = preview_bytes(frame) else { return };
    let due = with(|t| t.last_preview.is_none_or(|p| p.elapsed().as_millis() >= 1200)).unwrap_or(false);
    if !due {
        return;
    }
    let Some(path) = preview_path() else { return };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, image).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
        with(|t| {
            t.last_preview = Some(Instant::now());
            t.info.preview += 1;
        });
        write(true);
    }
}

/// A pass of ComfyUI is over: what it took is kept for the next estimates.
pub fn pass_done(ok: bool) {
    with(|t| {
        let Some(pass) = t.pass.take() else { return };
        t.passes_done += 1;
        // ComfyUI's history can say the end before its websocket does: over is over.
        t.last_stages = stages(&pass.nodes, None)
            .into_iter()
            .map(|mut s| {
                if ok {
                    s.state = "done".into();
                    s.finished = s.nodes;
                }
                s
            })
            .collect();
        if !ok {
            return;
        }
        let samplers: Vec<&Node> = pass.nodes.iter().filter(|n| n.kind == "sample" && !n.cached).collect();
        let end = Instant::now();
        let timing = PassTiming {
            before: pass.first_sampler.map_or(end - pass.submitted, |f| f - pass.submitted).as_secs_f64(),
            samplers: samplers.iter().map(|n| n.secs.unwrap_or(0.0)).collect(),
            steps: samplers.iter().map(|n| n.planned).collect(),
            after: pass.last_sampler_end.map_or(0.0, |l| (end - l).as_secs_f64()),
            work: pass.work,
        };
        t.learned.push((pass.key, timing));
    });
}

/// The run is over: its outcome, and the times learned.
pub fn finish(result: Result<&std::path::Path, &str>) {
    with(|t| {
        t.info.done = true;
        t.info.node = None;
        t.info.node_kind = None;
        t.info.eta_secs = Some(0);
        match result {
            Ok(path) => t.info.result = Some(path.display().to_string()),
            Err(why) => {
                if t.info.error.is_none() {
                    t.info.error = Some(why.to_owned());
                }
            }
        }
        if result.is_ok() {
            let end = Instant::now();
            if let Some(start) = t.start_done {
                t.timings.start = Some(blend(t.timings.start, (start - t.began).as_secs_f64()));
            }
            let passes: f64 = t.learned.iter().map(|(_, p)| p.total()).sum();
            let start = t.start_done.map_or(0.0, |s| (s - t.began).as_secs_f64());
            let tail = (end - t.began).as_secs_f64() - start - passes;
            if tail > 0.0 {
                t.timings.tail = Some(blend(t.timings.tail, tail));
            }
            for (key, new) in std::mem::take(&mut t.learned) {
                let merged = match t.timings.passes.get(&key) {
                    Some(old) if old.samplers.len() == new.samplers.len() => PassTiming {
                        before: blend(Some(old.before), new.before),
                        samplers: new.samplers.iter().zip(&old.samplers).map(|(n, o)| blend(Some(*o), *n)).collect(),
                        steps: new.steps.clone(),
                        after: blend(Some(old.after), new.after),
                        work: new.work,
                    },
                    _ => new,
                };
                // The samplers' old times are of the old steps: kept in step with the new.
                t.timings.passes.insert(key, merged);
            }
            save_timings(&t.timings);
        }
    });
    write(true);
}

// ---- What is left ----

/// What a pass will take, from the one learned: its samplers scaled by their steps and size.
fn pass_estimate(learned: &PassTiming, nodes: Option<&[Node]>, work: f64) -> f64 {
    let size = if learned.work > 0.0 && work > 0.0 { work / learned.work } else { 1.0 };
    let planned: Vec<u32> = nodes.map(|n| n.iter().filter(|n| n.kind == "sample" && !n.cached).map(|n| n.planned).collect()).unwrap_or_default();
    let samplers: f64 = learned
        .samplers
        .iter()
        .enumerate()
        .map(|(i, secs)| {
            let steps = match (planned.get(i), learned.steps.get(i)) {
                (Some(&now), Some(&then)) if now > 0 && then > 0 => f64::from(now) / f64::from(then),
                _ => 1.0,
            };
            secs * steps * size
        })
        .sum();
    learned.before + samplers + learned.after * size
}

/// What is left of the pass running: the sampler's pace, else what it took last time.
fn pass_left(pass: &Pass, learned: Option<&PassTiming>, step: u32) -> Option<f64> {
    let samplers: Vec<&Node> = pass.nodes.iter().filter(|n| n.kind == "sample" && !n.cached).collect();
    let size = learned.filter(|l| l.work > 0.0 && pass.work > 0.0).map_or(1.0, |l| pass.work / l.work);
    // Per sampler, the time a step takes: the live pace for the one running, else the learned.
    let learned_pace = |i: usize| -> Option<f64> {
        let l = learned?;
        let secs = *l.samplers.get(i)?;
        let steps = *l.steps.get(i)?;
        (steps > 0).then(|| secs / f64::from(steps) * size)
    };
    let running = samplers.iter().position(|n| pass.running.as_deref() == Some(n.id.as_str()));
    let over = samplers.iter().all(|n| n.secs.is_some());
    if pass.first_sampler.is_none() && running.is_none() && !over {
        // Not sampling yet: what the whole pass takes, less what went.
        let total = pass_estimate(learned?, Some(&pass.nodes), pass.work);
        return Some((total - pass.submitted.elapsed().as_secs_f64()).max(0.0));
    }
    let mut left = 0.0;
    for (i, node) in samplers.iter().enumerate() {
        if node.secs.is_some() {
            continue;
        }
        let pace = pass.pace.or_else(|| learned_pace(i))?;
        let steps = node.planned.max(1);
        let done = if Some(i) == running { step.min(steps) } else { 0 };
        left += f64::from(steps - done) * pace;
    }
    let after = learned.map_or(0.0, |l| l.after * size);
    let since = pass.last_sampler_end.filter(|_| over).map_or(0.0, |l| l.elapsed().as_secs_f64());
    Some(left + (after - since).max(if over { 2.0 } else { 0.0 }))
}

fn eta(t: &Tracker) -> Option<f64> {
    if t.info.done {
        return Some(0.0);
    }
    let tail = t.timings.tail.unwrap_or(15.0);
    let sound_later = t.info.with_sound && t.info.pass == "video";
    let sound = || t.timings.passes.get("sound").map(|p| pass_estimate(p, None, 0.0));
    let later = |left: f64| -> Option<f64> {
        let sound = if sound_later { sound()? } else { 0.0 };
        Some(left + sound + tail)
    };
    match (&t.pass, t.info.phase) {
        (_, 5) => Some(tail),
        (_, 6) => Some(tail / 2.0),
        (Some(pass), _) => later(pass_left(pass, t.timings.passes.get(&pass.key), t.info.step)?),
        (None, _) if t.passes_done == 0 => {
            let key = if t.info.pass == "sound" { "sound" } else { t.info.workflow.as_str() };
            let pass = pass_estimate(t.timings.passes.get(key)?, None, 0.0);
            let start = (t.timings.start.unwrap_or(30.0) - t.began.elapsed().as_secs_f64()).max(5.0);
            later(start + pass)
        }
        // Between the video and its sound.
        (None, _) => Some(sound().unwrap_or(60.0) + tail),
    }
}

fn write(force: bool) {
    let stored = with(|t| {
        if !force && t.last_write.is_some_and(|w| w.elapsed().as_millis() < 500) {
            return None;
        }
        t.last_write = Some(Instant::now());
        t.info.elapsed_secs = t.began.elapsed().as_secs() as u32;
        t.info.eta_secs = eta(t).map(|s| s.round().max(0.0) as u32);
        t.info.stages = t.pass.as_ref().map_or_else(|| t.last_stages.clone(), |p| stages(&p.nodes, p.running.as_deref()));
        Some(Stored { info: t.info.clone(), pid: std::process::id(), written_ms: now_ms() })
    })
    .flatten();
    let (Some(stored), Some(path)) = (stored, live_path()) else { return };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_string(&stored).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Written again now and then while nothing comes (a long node without steps): the time goes on.
pub fn tick() {
    write(false);
}

// ---- Read by the service ----

/// The generation running or just over, as it stands now; none when none ran lately.
pub fn read() -> Option<StudioLiveInfo> {
    let path = live_path()?;
    // Written by renaming: a read that falls between is tried again.
    let text = std::fs::read_to_string(&path).or_else(|_| {
        std::thread::sleep(std::time::Duration::from_millis(40));
        std::fs::read_to_string(&path)
    });
    let stored: Stored = serde_json::from_str(&text.ok()?).ok()?;
    let mut info = stored.info;
    let gone = now_ms().saturating_sub(stored.written_ms) / 1000;
    if info.done {
        // Over for an hour: nothing to show.
        return (gone < 3600).then_some(info);
    }
    if !po_tools::jobs::process_alive(stored.pid) {
        info.done = true;
        info.eta_secs = None;
        info.node = None;
        info.error.get_or_insert_with(|| po_i18n::t!("studio.live_stopped").to_owned());
        return (gone < 3600).then_some(info);
    }
    info.elapsed_secs += gone as u32;
    info.eta_secs = info.eta_secs.map(|e| e.saturating_sub(gone as u32));
    if info.node.is_some()
        && let Some(stage) = info.stages.iter_mut().find(|s| s.state == "running")
    {
        stage.secs += gone as f32;
    }
    Some(info)
}

/// The preview image of the generation (JPEG or PNG).
pub fn preview_image() -> Option<Vec<u8>> {
    std::fs::read(preview_path()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wan() -> Value {
        json!({
            "1": {"class_type": "UNETLoader", "inputs": {"unet_name": "wan.safetensors"}},
            "2": {"class_type": "CLIPLoader", "inputs": {}},
            "3": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["2", 0], "text": "a cat"}},
            "4": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["2", 0], "text": ""}},
            "5": {"class_type": "Wan22ImageToVideoLatent", "inputs": {"vae": ["11", 0], "width": 640, "height": 352, "length": 49}},
            "6": {"class_type": "KSamplerAdvanced", "inputs": {"model": ["1", 0], "positive": ["3", 0], "negative": ["4", 0], "latent_image": ["5", 0], "steps": 20, "start_at_step": 0, "end_at_step": 10}},
            "7": {"class_type": "KSamplerAdvanced", "inputs": {"model": ["1", 0], "positive": ["3", 0], "negative": ["4", 0], "latent_image": ["6", 0], "steps": 20, "start_at_step": 10, "end_at_step": 10000}},
            "8": {"class_type": "VAEDecode", "inputs": {"samples": ["7", 0]}},
            "9": {"class_type": "SaveVideo", "inputs": {"video": ["8", 0]}},
            "10": {"class_type": "KSamplerSelect", "inputs": {}},
            "11": {"class_type": "VAELoader", "inputs": {}}
        })
    }

    #[test]
    fn a_graph_runs_in_stages_with_its_samplers_steps() {
        let nodes = nodes_of(&wan(), &HashMap::new());
        let kinds: Vec<String> = stages(&nodes, None).into_iter().map(|s| s.kind).collect();
        assert_eq!(kinds, ["load", "text", "latent", "sample", "decode", "save"]);
        let steps: Vec<u32> = nodes.iter().filter(|n| n.kind == "sample").map(|n| n.planned).collect();
        assert_eq!(steps, [10, 10]);
        assert_eq!(work_of(&wan()), 640.0 * 352.0 * 49.0);
        assert_eq!(kind_of("KSamplerSelect"), "other");
        assert_eq!(kind_of("VHS_VideoCombine"), "save");
        assert_eq!(kind_of("LoadImage"), "image");
        assert_eq!(kind_of("UnetLoaderGGUF"), "load");
    }

    #[test]
    fn what_is_left_follows_the_pace_then_the_runs_before() {
        let mut nodes = nodes_of(&wan(), &HashMap::new());
        let now = Instant::now();
        for n in nodes.iter_mut().filter(|n| n.kind != "sample" && n.depth < 2) {
            n.secs = Some(1.0);
        }
        let sampler = nodes.iter().find(|n| n.kind == "sample").map(|n| n.id.clone()).unwrap_or_default();
        let pass = Pass {
            key: "wan".into(),
            running: Some(sampler.clone()),
            submitted: now,
            work: work_of(&wan()),
            sampler: Some((sampler, now, 1)),
            pace: Some(3.0),
            first_sampler: Some(now),
            last_sampler_end: None,
            nodes,
        };
        // 4 of 10 steps done, then 10 more: 16 steps at 3 s.
        let left = pass_left(&pass, None, 4).unwrap_or_default();
        assert!((left - 48.0).abs() < 0.01, "{left}");
        // Learned: 20 s after the samplers.
        let learned = PassTiming { before: 10.0, samplers: vec![30.0, 30.0], steps: vec![10, 10], after: 20.0, work: work_of(&wan()) };
        let left = pass_left(&pass, Some(&learned), 4).unwrap_or_default();
        assert!((left - 68.0).abs() < 0.01, "{left}");
        // Twice the size, twice the time per sampler (learned).
        assert!((pass_estimate(&learned, None, learned.work * 2.0) - (10.0 + 120.0 + 40.0)).abs() < 0.01);
    }

    /// A run followed through a ComfyUI's websocket (a fake one saying what a real one says):
    /// the stages, the steps, the preview, the outcome, and the times learned.
    #[tokio::test]
    async fn a_run_is_followed_through_comfyuis_websocket() {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message;
        let folder = tempfile::tempdir().unwrap();
        *TEST_DIR.lock().unwrap() = Some(folder.path().to_path_buf());
        let spec = crate::video::Spec { prompt: "a cat".into(), workflow: "wan".into(), ..Default::default() };
        begin(&spec);
        phase(4);
        graph(&wan(), false);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let say = |v: Value| Message::Text(v.to_string().into());
            ws.send(say(json!({"type": "execution_start", "data": {"prompt_id": "p"}}))).await.unwrap();
            ws.send(say(json!({"type": "execution_cached", "data": {"nodes": ["1", "2"], "prompt_id": "p"}}))).await.unwrap();
            for node in ["11", "3", "4", "5", "6"] {
                ws.send(say(json!({"type": "executing", "data": {"node": node, "prompt_id": "p"}}))).await.unwrap();
            }
            for step in 1..=4 {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                ws.send(say(json!({"type": "progress", "data": {"value": step, "max": 10, "node": "6", "prompt_id": "p"}}))).await.unwrap();
            }
            let mut frame = vec![0, 0, 0, 1, 0, 0, 0, 1];
            frame.extend_from_slice(b"JPEGDATA");
            ws.send(Message::Binary(frame.into())).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            ws.close(None).await.unwrap();
        });
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?clientId=t")).await.unwrap();
        crate::video::follow_comfy(Some(socket)).await;
        server.await.unwrap();
        let live = read().unwrap();
        assert_eq!(live.node.as_deref(), Some("KSamplerAdvanced"));
        assert_eq!(live.node_kind.as_deref(), Some("sample"));
        assert_eq!((live.step, live.steps), (4, 10));
        assert!(live.secs_per_step.is_some_and(|p| p > 0.0));
        assert_eq!(live.preview, 1);
        assert_eq!(preview_image().as_deref(), Some(&b"JPEGDATA"[..]));
        let stage = |k: &str| live.stages.iter().find(|s| s.kind == k).cloned().unwrap();
        assert_eq!(stage("load").state, "done");
        assert!(!stage("load").cached, "the VAE ran, it was not cached");
        assert_eq!(stage("text").state, "done");
        assert_eq!((stage("sample").state.as_str(), stage("sample").nodes, stage("sample").finished), ("running", 2, 0));
        assert_eq!(stage("decode").state, "waiting");
        // 6 steps left of this pass and 10 of the next at the pace seen: a time left, no history.
        assert!(live.eta_secs.is_some());
        // The rest of the run, then its end.
        for (kind, node) in [("executing", Some("7")), ("executing", Some("8")), ("executing", Some("9")), ("executing", None)] {
            event(&json!({"type": kind, "data": {"node": node, "prompt_id": "p"}}));
        }
        event(&json!({"type": "execution_success", "data": {"prompt_id": "p"}}));
        pass_done(true);
        phase(5);
        finish(Ok(std::path::Path::new("C:/out/po_00001.mp4")));
        let live = read().unwrap();
        assert!(live.done && live.error.is_none());
        assert_eq!(live.result.as_deref(), Some("C:/out/po_00001.mp4"));
        assert_eq!(live.stages.len(), 6);
        assert!(live.stages.iter().all(|s| s.state == "done"), "{:?}", live.stages);
        let learned = load_timings();
        let pass = learned.passes.get("wan").unwrap();
        assert_eq!(pass.steps, [10, 10]);
        assert!(learned.start.is_some());
        *TEST_DIR.lock().unwrap() = None;
    }

    #[test]
    fn a_preview_frame_gives_its_image() {
        let mut frame = vec![0, 0, 0, 1, 0, 0, 0, 1];
        frame.extend_from_slice(b"JPEG");
        assert_eq!(preview_bytes(&frame), Some(&b"JPEG"[..]));
        let mut with_meta = vec![0, 0, 0, 4, 0, 0, 0, 2];
        with_meta.extend_from_slice(b"{}PNG");
        assert_eq!(preview_bytes(&with_meta), Some(&b"PNG"[..]));
        assert_eq!(preview_bytes(&[0, 0, 0, 2, 0, 0, 0, 1, 9]), None);
        assert_eq!(preview_bytes(&[0, 0, 0, 1]), None);
    }
}
