//! The Studio: what Po generates (videos now, images and sound to come), in one place - the
//! gallery of what was made, the workflows and what each needs, the models on this PC, and
//! ComfyUI's state. Read by the phone's Studio screen and the terminal's `/studio`.

use std::path::{Path, PathBuf};

use po_wire::{StudioInfo, StudioItemInfo, StudioModelGroup, StudioWorkflowInfo};

use crate::video::{VideoConfig, load_config};

/// What a generated file is, from its extension.
pub fn kind_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "webm" | "mov" | "mkv" => "video",
        "png" | "jpg" | "jpeg" | "webp" => "image",
        "gif" => "image",
        "wav" | "mp3" | "flac" | "ogg" | "m4a" => "audio",
        _ => return None,
    })
}

/// What Po wrote beside a file it generated: the prompt, the workflow, the image it started from.
pub fn sidecar(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.po.json", path.display()))
}

/// The generated files, the latest first (at most `limit`).
pub fn gallery(config: &VideoConfig, limit: usize) -> Vec<StudioItemInfo> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<(PathBuf, std::fs::Metadata)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if depth > 0 {
                    walk(&path, depth - 1, out);
                }
            } else if kind_of(&path).is_some() {
                out.push((path, meta));
            }
        }
    }
    let mut found = Vec::new();
    walk(Path::new(&config.output_dir), 3, &mut found);
    found.sort_by_key(|(_, m)| std::cmp::Reverse(m.modified().ok()));
    found
        .into_iter()
        .take(limit)
        .map(|(path, meta)| {
            let about: serde_json::Value = std::fs::read_to_string(sidecar(&path)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let text = |k: &str| about.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            StudioItemInfo {
                kind: kind_of(&path).unwrap_or("video").into(),
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                bytes: meta.len(),
                modified: meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
                prompt: text("prompt"),
                workflow: text("workflow"),
                seconds: about.get("seconds").and_then(|v| v.as_f64()).map(|s| s as f32),
                path: path.display().to_string(),
            }
        })
        .collect()
}

/// A small JPEG of a generated file (its first frame for a video), kept once made.
pub fn thumbnail(path: &Path) -> Result<Vec<u8>, String> {
    let dir = dirs::config_dir().ok_or("no data folder")?.join("po").join("video").join("thumbs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let key = path.display().to_string().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    let thumb = dir.join(format!("{key:016x}.jpg"));
    if !thumb.is_file() {
        let mut command = std::process::Command::new("ffmpeg");
        command.args(["-v", "error", "-y", "-i"]).arg(path).args(["-vf", "scale=360:-2", "-frames:v", "1", "-q:v", "5"]).arg(&thumb);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let ok = command.output().map_err(|e| format!("ffmpeg: {e}"))?.status.success();
        if !ok {
            return Err(format!("{}: no thumbnail", path.display()));
        }
    }
    std::fs::read(&thumb).map_err(|e| e.to_string())
}

/// The folders ComfyUI reads its models from: its own `models`, and the shared ones of
/// `--extra-model-paths-config` (`base_path` and each kind's subfolder).
pub fn model_roots(config: &VideoConfig) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let own = Path::new(&config.comfy_dir).join("models");
    if let Ok(entries) = std::fs::read_dir(&own) {
        for entry in entries.flatten().filter(|e| e.path().is_dir()) {
            roots.push((entry.file_name().to_string_lossy().into_owned(), entry.path()));
        }
    }
    let yaml = config.extra_args.iter().position(|a| a == "--extra-model-paths-config").and_then(|i| config.extra_args.get(i + 1));
    if let Some(text) = yaml.and_then(|p| std::fs::read_to_string(p).ok()) {
        let mut base = None;
        for line in text.lines() {
            let line = line.trim();
            let Some((key, value)) = line.split_once(':') else { continue };
            let key = key.trim().trim_matches('\'').trim_matches('"');
            let value = value.trim().trim_matches('\'').trim_matches('"');
            if key == "base_path" {
                base = Some(PathBuf::from(value));
            } else if let Some(base) = &base
                && !value.is_empty()
                && !value.starts_with('|')
                && key != "is_default"
            {
                roots.push((key.to_owned(), base.join(value.trim_end_matches('/'))));
            }
        }
    }
    roots
}

/// The model files by kind (diffusion models, text encoders, VAE, LoRA…), with their sizes.
pub fn models(config: &VideoConfig) -> Vec<StudioModelGroup> {
    let mut groups: Vec<StudioModelGroup> = Vec::new();
    for (kind, dir) in model_roots(config) {
        // ComfyUI reads its model folders with their subfolders.
        let mut files: Vec<(String, u64)> = Vec::new();
        let mut stack = vec![(dir.clone(), 0)];
        while let Some((folder, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    if depth < 3 {
                        stack.push((path, depth + 1));
                    }
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let lower = name.to_lowercase();
                if [".safetensors", ".gguf", ".pt", ".pth", ".ckpt", ".bin", ".sft"].iter().any(|x| lower.ends_with(x)) {
                    files.push((name, e.metadata().map_or(0, |m| m.len())));
                }
            }
        }
        if files.is_empty() {
            continue;
        }
        files.sort();
        match groups.iter_mut().find(|g| g.kind == kind) {
            Some(group) => {
                for (name, bytes) in files {
                    if !group.files.contains(&name) {
                        group.files.push(name);
                        group.bytes += bytes;
                    }
                }
            }
            None => groups.push(StudioModelGroup { kind, bytes: files.iter().map(|f| f.1).sum(), files: files.into_iter().map(|f| f.0).collect() }),
        }
    }
    groups.sort_by(|a, b| a.kind.cmp(&b.kind));
    groups
}

/// The model files a workflow names (its loaders' values), and those not on this PC.
fn needed_models(workflow: &serde_json::Value, present: &[String]) -> (Vec<String>, Vec<String>) {
    let workflow = &crate::subgraph::flatten(workflow);
    let mut named = Vec::new();
    let mut visit = |v: &serde_json::Value| {
        if let Some(s) = v.as_str() {
            let lower = s.to_lowercase();
            if [".safetensors", ".gguf", ".pt", ".pth", ".ckpt"].iter().any(|x| lower.ends_with(x)) && !named.contains(&s.to_owned()) {
                named.push(s.to_owned());
            }
        }
    };
    if let Some(nodes) = workflow.get("nodes").and_then(|n| n.as_array()) {
        for node in nodes {
            for v in node.get("widgets_values").and_then(|w| w.as_array()).into_iter().flatten() {
                visit(v);
            }
        }
    } else if let Some(nodes) = workflow.as_object() {
        for node in nodes.values() {
            for v in node.get("inputs").and_then(|i| i.as_object()).into_iter().flat_map(|o| o.values()) {
                visit(v);
            }
        }
    }
    let missing = named.iter().filter(|n| !present.iter().any(|p| p.eq_ignore_ascii_case(n.rsplit(['/', '\\']).next().unwrap_or(n)))).cloned().collect();
    (named, missing)
}

/// What the workflow makes: video, image or sound, from its output nodes.
fn output_kind(workflow: &serde_json::Value) -> &'static str {
    let text = workflow.to_string();
    if text.contains("SaveVideo") || text.contains("VHS_VideoCombine") || text.contains("CreateVideo") {
        "video"
    } else if text.contains("SaveAudio") {
        "audio"
    } else {
        "image"
    }
}

pub fn workflows(config: &VideoConfig, present: &[String]) -> Vec<StudioWorkflowInfo> {
    // Every model file ComfyUI reads, by its kind and name: where each is.
    let mut files: Vec<(String, String, PathBuf)> = Vec::new();
    for (kind, dir) in model_roots(config) {
        let mut stack = vec![(dir, 0)];
        while let Some((folder, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    if depth < 3 {
                        stack.push((path, depth + 1));
                    }
                } else {
                    files.push((kind.clone(), e.file_name().to_string_lossy().into_owned(), path));
                }
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(&config.workflows_dir) else { return Vec::new() };
    let mut out: Vec<StudioWorkflowInfo> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter_map(|e| {
            let workflow: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            let name = e.path().file_stem()?.to_string_lossy().into_owned();
            let (models, missing) = needed_models(&workflow, present);
            let own = crate::video::settings(&workflow);
            // Each model and what could take its place: the same kind, the same format.
            let slots = crate::studio_models::needed(&workflow)
                .into_iter()
                .map(|n| {
                    let gguf = n.file.to_lowercase().ends_with(".gguf");
                    let lora = n.kind == "loras";
                    let alias = |k: &str| k == n.kind || (n.kind == "diffusion_models" && k == "unet") || (n.kind == "text_encoders" && k == "clip");
                    let bare = n.file.rsplit(['/', '\\']).next().unwrap_or(&n.file).to_owned();
                    // Only the files of the same architecture, read from their headers: the one the
                    // workflow names first.
                    let own = files.iter().find(|(k, name, _)| alias(k) && name.eq_ignore_ascii_case(&bare)).and_then(|(_, _, p)| crate::model_signature::signature(p, lora));
                    let mut choices: Vec<String> = Vec::new();
                    if let Some(own) = own {
                        choices.push(bare.clone());
                        for (k, name, path) in &files {
                            if alias(k) && name.to_lowercase().ends_with(".gguf") == gguf && !choices.contains(name) && crate::model_signature::signature(path, lora) == Some(own) {
                                choices.push(name.clone());
                            }
                        }
                    }
                    po_wire::StudioSlotInfo { file: n.file, kind: n.kind.into(), choices }
                })
                .collect();
            Some(StudioWorkflowInfo {
                steps: own.steps,
                cfg: own.cfg,
                slots,
                width: own.width,
                height: own.height,
                frames: own.frames,
                fps: own.fps,
                default: config.default_workflow.as_deref() == Some(name.as_str()),
                needs_image: crate::video::needs_image(&workflow),
                takes_image: crate::video::takes_image(&workflow),
                kind: output_kind(&workflow).into(),
                models,
                missing,
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| b.default.cmp(&a.default).then(a.name.cmp(&b.name)));
    out
}

/// Everything the Studio shows.
pub async fn info() -> StudioInfo {
    let Some(config) = load_config() else {
        return StudioInfo { set_up: false, ..StudioInfo::default() };
    };
    // Whether ComfyUI answers and what lies on disk do not depend on each other: asked together.
    // A stopped ComfyUI is told by the connection refused, not by the two seconds Windows takes
    // to give up on a closed local port.
    let config2 = config.clone();
    let (running, walked) = tokio::join!(
        async {
            let Ok(client) = reqwest::Client::builder().connect_timeout(std::time::Duration::from_millis(300)).build() else { return false };
            client
                .get(format!("http://127.0.0.1:{}/system_stats", config.port.unwrap_or(8188)))
                .timeout(std::time::Duration::from_secs(2))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        },
        tokio::task::spawn_blocking(move || walk(&config2))
    );
    StudioInfo { comfy_running: running, ..walked.unwrap_or_default() }
}

/// What lies on disk: every model's header read, Po's ComfyUI versions measured. Minutes on a cold
/// hard drive - never on the thread that draws (`/studio` froze the terminal, 2026-12-12).
fn walk(config: &VideoConfig) -> StudioInfo {
    let (models, gallery) = (models(config), gallery(config, 60));
    let present: Vec<String> = models.iter().flat_map(|g| g.files.iter().cloned()).collect();
    let nodes = std::fs::read_dir(Path::new(&config.comfy_dir).join("custom_nodes"))
        .map(|e| e.flatten().filter(|d| d.path().is_dir() && !d.file_name().to_string_lossy().starts_with("__")).map(|d| d.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    StudioInfo {
        set_up: true,
        comfy_dir: config.comfy_dir.clone(),
        comfy_ready: Path::new(&config.python).is_file(),
        comfy_running: false,
        gpu: config.gpu.clone(),
        output_dir: config.output_dir.clone(),
        workflows_dir: config.workflows_dir.clone(),
        workflows: workflows(config, &present),
        models,
        gallery,
        nodes,
        job: crate::studio::current_job(),
        comfy_version: crate::video::comfy_version(&config.comfy_dir),
        comfy_managed: Path::new(&config.comfy_dir).starts_with(po_local::install::root()),
        comfy_installs: comfy_installs(po_local::install::installs(po_local::install::COMFY), &config.comfy_dir),
        comfy_outside: config.outside_comfy_dir.clone().or_else(|| (!Path::new(&config.comfy_dir).starts_with(po_local::install::root())).then(|| config.comfy_dir.clone())),
    }
}

/// Po's ComfyUI versions. The one in use is the one the Studio runs (`comfy_dir`), not the last
/// one Po installed or chose: going back to the user's own ComfyUI leaves Po's versions all idle.
pub fn comfy_installs(installs: Vec<po_local::install::Install>, comfy_dir: &str) -> Vec<po_wire::EngineInstallInfo> {
    installs
        .into_iter()
        .map(|i| po_wire::EngineInstallInfo {
            active: !comfy_dir.is_empty() && Path::new(comfy_dir).starts_with(&i.path),
            folder: i.folder,
            release: i.receipt.release,
            build: i.receipt.build,
            backend: i.receipt.backend,
            bytes: i.bytes,
        })
        .collect()
}

#[cfg(test)]
mod comfy_install_tests {
    use po_local::install::{Install, Receipt};
    use std::path::PathBuf;

    /// A version Po installed then left for the user's own ComfyUI is not said to be in use.
    #[test]
    fn the_version_in_use_is_the_one_the_studio_runs() {
        let path = PathBuf::from(r"C:\po\engines\comfyui\v0.47.0-nvidia");
        let ours = || vec![Install { folder: "v0.47.0-nvidia".into(), path: path.clone(), receipt: Receipt::default(), active: true, bytes: 0 }];
        let own = super::comfy_installs(ours(), r"C:\Users\someone\ComfyUI");
        let used = super::comfy_installs(ours(), &path.join("ComfyUI").display().to_string());
        assert!(!own[0].active, "the user's own ComfyUI runs: Po's version is idle");
        assert!(used[0].active);
    }
}

// ---- A generation started from the Studio (not from a session) ----

static JOB: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The job of the generation running (from the Studio or a session), and its last line (`4/6 generating…`, `VIDEO: …`).
pub fn current_job() -> Option<po_wire::StudioJobInfo> {
    // A session's `generate` runs as its own job: the generation followed says which.
    // A Studio job just started has not written yet: the newer log of the two says.
    let live = crate::studio_live::read().and_then(|l| l.job);
    let ours = JOB.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let written = |id: &String| po_tools::jobs::log_path(id).and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
    let id = match (live, ours) {
        (Some(a), Some(b)) if a != b => {
            if written(&b) > written(&a) {
                b
            } else {
                a
            }
        }
        (a, b) => a.or(b)?,
    };
    let log = po_tools::jobs::log_path(&id)?;
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_owned();
    let video = text.lines().find_map(|l| l.strip_prefix("RESULT: ").or_else(|| l.strip_prefix("VIDEO: "))).map(str::to_owned);
    let failed = text.lines().find(|l| l.contains("failed")).map(str::to_owned);
    let done = video.is_some() || failed.is_some();
    Some(po_wire::StudioJobInfo { id, step: last, video, error: failed, done })
}

/// Starts a generation from the Studio: the image comes from the PC (`image`) or the phone (`data`).
#[allow(clippy::too_many_arguments)]
pub fn generate(
    prompt: String,
    negative: Option<String>,
    workflow: Option<String>,
    image: Option<String>,
    data: Option<String>,
    name: Option<String>,
    size: Option<(u32, u32)>,
    seconds: Option<f32>,
    sound: Option<String>,
    tuning: crate::video::Tuning,
) -> Result<String, String> {
    use base64::Engine;
    let config = load_config().ok_or("no Studio set up (po studio setup)")?;
    if current_job().is_some_and(|j| !j.done) {
        return Err(po_i18n::t!("studio.busy").to_owned());
    }
    let present: Vec<String> = models(&config).into_iter().flat_map(|g| g.files).collect();
    let list = workflows(&config, &present);
    let chosen = workflow.or_else(|| config.default_workflow.clone()).or_else(|| list.first().map(|w| w.name.clone())).ok_or("no workflow")?;
    let info = list.iter().find(|w| w.name == chosen).ok_or_else(|| format!("no workflow {chosen}"))?;
    let dir = dirs::config_dir().ok_or("no data folder")?.join("po").join("video");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let image = match (image, data) {
        (Some(path), _) => Some(path),
        (None, Some(data)) => {
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
            let ext = name.as_deref().and_then(|n| Path::new(n).extension()).map_or("png".into(), |e| e.to_string_lossy().into_owned());
            let path = dir.join(format!("{stamp}-input.{ext}"));
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            Some(path.display().to_string())
        }
        (None, None) => None,
    };
    if info.needs_image && image.is_none() {
        return Err(po_i18n::t!("studio.needs_image", workflow = chosen).to_owned());
    }
    let spec = crate::video::Spec { prompt, negative, image, workflow: chosen, width: size.map(|s| s.0), height: size.map(|s| s.1), seconds, sound, sound_only: None, tuning };
    launch(&spec, &dir, &stamp)
}

/// Adds a sound to a video of the gallery (MMAudio), as a job of its own.
pub fn add_sound(path: &str, sound: Option<String>) -> Result<String, String> {
    let config = load_config().ok_or("no Studio set up (po studio setup)")?;
    if current_job().is_some_and(|j| !j.done) {
        return Err(po_i18n::t!("studio.busy").to_owned());
    }
    let file = Path::new(path);
    let inside = file.canonicalize().ok().zip(Path::new(&config.output_dir).canonicalize().ok()).is_some_and(|(f, o)| f.starts_with(o));
    if !inside || kind_of(file) != Some("video") {
        return Err(format!("{path}: not a video of the Studio"));
    }
    crate::sound::models(&config)?;
    let about: serde_json::Value = std::fs::read_to_string(sidecar(file)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let prompt = about.get("prompt").and_then(|p| p.as_str()).unwrap_or_default().to_owned();
    let dir = dirs::config_dir().ok_or("no data folder")?.join("po").join("video");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let spec = crate::video::Spec { prompt, sound: Some(sound.unwrap_or_default()), sound_only: Some(path.to_owned()), ..Default::default() };
    launch(&spec, &dir, &stamp)
}

fn launch(spec: &crate::video::Spec, dir: &Path, stamp: &str) -> Result<String, String> {
    let spec_path = dir.join(format!("{stamp}.json"));
    std::fs::write(&spec_path, serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let po = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "po".into());
    let command = format!("\"{po}\" studio run \"{}\"", spec_path.display());
    let what = if spec.sound_only.is_some() { "sound" } else { "studio" };
    let job = po_tools::jobs::start(&command, dir, &format!("{what}: {}", spec.prompt.chars().take(50).collect::<String>()), None)?;
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = Some(job.id.clone());
    Ok(job.id)
}

/// Adds a workflow (ComfyUI JSON, interface or API format) to the Studio's folder.
pub fn import_workflow(name: &str, text: &str) -> Result<String, String> {
    save_workflow(name, text, false)
}

/// Saves a workflow into the Studio, or as a draft (`drafts/<name>`, tried with `generate` and
/// not offered in the Studio until it is kept).
pub fn save_workflow(name: &str, text: &str, draft: bool) -> Result<String, String> {
    let config = load_config().ok_or("no Studio set up")?;
    let workflow: serde_json::Value = serde_json::from_str(text).map_err(|e| json_error(text, &e))?;
    let has_nodes = workflow.get("nodes").and_then(|n| n.as_array()).is_some_and(|n| !n.is_empty())
        || workflow.as_object().is_some_and(|o| o.values().any(|n| n.get("class_type").is_some()));
    if !has_nodes {
        return Err("not a ComfyUI workflow".into());
    }
    let clean: String = name.trim().trim_end_matches(".json").chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if clean.is_empty() {
        return Err("no name".into());
    }
    let dir = if draft { Path::new(&config.workflows_dir).join(crate::video::DRAFTS) } else { PathBuf::from(&config.workflows_dir) };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{clean}.json")), text).map_err(|e| e.to_string())?;
    Ok(if draft { format!("{}/{clean}", crate::video::DRAFTS) } else { clean })
}

/// Where a JSON text is wrong, with its line quoted: enough to fix that line alone.
fn json_error(text: &str, e: &serde_json::Error) -> String {
    let line = text.lines().nth(e.line().saturating_sub(1)).unwrap_or("").trim_end();
    let caret = " ".repeat(e.column().saturating_sub(1).min(line.len()));
    format!("not a JSON file: {e}
{line}
{caret}^
(fix this line and send the workflow again)")
}

/// A draft that works joins the Studio, under its own name.
pub fn keep_draft(name: &str) -> Result<String, String> {
    let config = load_config().ok_or("no Studio set up")?;
    let bare = name.replace('\\', "/");
    let bare = bare.trim_start_matches(&format!("{}/", crate::video::DRAFTS)).trim_end_matches(".json");
    let from = Path::new(&config.workflows_dir).join(crate::video::DRAFTS).join(format!("{bare}.json"));
    if bare.is_empty() || bare.contains('/') || !from.is_file() {
        return Err(format!("no draft {name}"));
    }
    let to = Path::new(&config.workflows_dir).join(format!("{bare}.json"));
    if to.exists() {
        // The one it replaces is kept aside, like a removed one.
        let aside = Path::new(&config.workflows_dir).join(".removed");
        std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
        std::fs::rename(&to, aside.join(format!("{bare}.json"))).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
    Ok(bare.to_owned())
}

/// Removes a generated file (and what Po wrote beside it), only under the output folder.
pub fn remove(path: &str) -> Result<(), String> {
    let config = load_config().ok_or("no Studio set up")?;
    let file = Path::new(path);
    let inside = file.canonicalize().ok().zip(Path::new(&config.output_dir).canonicalize().ok()).is_some_and(|(f, o)| f.starts_with(o));
    if !inside || kind_of(file).is_none() {
        return Err(format!("{path}: not a file of the Studio"));
    }
    std::fs::remove_file(file).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(sidecar(file));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A draft is not in the Studio's list, `generate` finds it by its name, and once kept it is.
    #[test]
    fn a_wrong_json_says_its_line() {
        let text = "{
  \"a\": {\"link\": 9],
  \"b\": 1
}";
        let e = serde_json::from_str::<serde_json::Value>(text).unwrap_err();
        let said = json_error(text, &e);
        assert!(said.contains("\"a\": {\"link\": 9],"), "{said}");
    }

    #[test]
    fn a_draft_is_tried_then_kept() {
        let _guard = crate::video::TEST_CONFIG.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let workflows = dir.path().join("workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        let config = crate::video::VideoConfig { workflows_dir: workflows.display().to_string(), ..Default::default() };
        let previous = std::env::var_os("PO_VIDEO_CONFIG");
        let file = dir.path().join("video.toml");
        std::fs::write(&file, toml::to_string(&config).unwrap()).unwrap();
        // SAFETY: the tests that touch it hold TEST_CONFIG.
        unsafe { std::env::set_var("PO_VIDEO_CONFIG", &file) };
        let body = r#"{"9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "x"}}}"#;
        assert_eq!(save_workflow("Mon paysage", body, true).unwrap(), "drafts/Mon_paysage");
        assert!(crate::video::workflows(&config).is_empty());
        assert_eq!(crate::video::drafts(&config), vec![("drafts/Mon_paysage".to_owned(), false)]);
        assert!(keep_draft("drafts/nothing").is_err());
        assert_eq!(keep_draft("drafts/Mon_paysage").unwrap(), "Mon_paysage");
        assert_eq!(crate::video::workflows(&config), vec![("Mon_paysage".to_owned(), false)]);
        assert!(crate::video::drafts(&config).is_empty());
        match previous {
            Some(v) => unsafe { std::env::set_var("PO_VIDEO_CONFIG", v) },
            None => unsafe { std::env::remove_var("PO_VIDEO_CONFIG") },
        }
    }

    #[test]
    fn a_workflow_says_what_it_makes_and_which_models_it_lacks() {
        let workflow = serde_json::json!({"nodes": [
            {"id": 2, "type": "UnetLoaderGGUF", "widgets_values": ["Wan-HIGH.gguf"]},
            {"id": 4, "type": "CLIPLoader", "widgets_values": ["umt5.safetensors", "wan"]},
            {"id": 13, "type": "SaveVideo", "widgets_values": ["video/x", "auto", "auto"]}
        ]});
        let (named, missing) = needed_models(&workflow, &["umt5.safetensors".into()]);
        assert_eq!(named, vec!["Wan-HIGH.gguf", "umt5.safetensors"]);
        assert_eq!(missing, vec!["Wan-HIGH.gguf"]);
        assert_eq!(output_kind(&workflow), "video");
        assert_eq!(kind_of(Path::new("a/b.MP4")), Some("video"));
        assert_eq!(kind_of(Path::new("a/b.txt")), None);
    }
}
