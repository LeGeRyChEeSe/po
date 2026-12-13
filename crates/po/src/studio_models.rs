//! The models a workflow lacks, found and downloaded. A workflow names its model files only
//! (`wan_2.1_vae.safetensors`), in its loaders; where each one goes follows from its loader (a
//! VAE loader reads `models/vae`). Where it comes from: the address the workflow itself gives
//! (ComfyUI's templates carry one per model), else a search on Hugging Face - a repository is
//! only taken when it holds a file of exactly that name, and the file is checked against the
//! SHA-256 Hugging Face publishes. Nothing is downloaded before the user sees what and how much.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use po_local::fetch::{self, RepoFile};
use serde_json::Value;

use crate::video::VideoConfig;

/// A model file a workflow names: the loader that reads it, the folder it goes in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needed {
    pub file: String,
    pub kind: &'static str,
    /// The address the workflow gives for it, when it does.
    pub url: Option<String>,
}

/// The models folder a loader reads.
fn kind_of_loader(loader: &str) -> Option<&'static str> {
    Some(match loader {
        "UnetLoaderGGUF" | "UNETLoader" | "UnetLoaderGGUFAdvanced" | "DiffusionModelLoaderKJ" => "diffusion_models",
        "CLIPLoader" | "DualCLIPLoader" | "TripleCLIPLoader" | "CLIPLoaderGGUF" | "DualCLIPLoaderGGUF" => "text_encoders",
        "VAELoader" | "VAELoaderKJ" => "vae",
        "LoraLoader" | "LoraLoaderModelOnly" | "LoraModelLoader" => "loras",
        "CLIPVisionLoader" => "clip_vision",
        "CheckpointLoaderSimple" | "ImageOnlyCheckpointLoader" => "checkpoints",
        "UpscaleModelLoader" => "upscale_models",
        "ControlNetLoader" => "controlnet",
        "AudioEncoderLoader" => "audio_encoders",
        "MMAudioModelLoader" | "MMAudioFeatureUtilsLoader" => "mmaudio",
        _ => return None,
    })
}

fn is_model_file(s: &str) -> bool {
    let lower = s.to_lowercase();
    [".safetensors", ".gguf", ".pt", ".pth", ".ckpt", ".bin", ".sft"].iter().any(|x| lower.ends_with(x))
}

/// The model files a workflow names, with their folder (interface or API format).
pub fn needed(workflow: &Value) -> Vec<Needed> {
    let workflow = &crate::subgraph::flatten(workflow);
    let mut out: Vec<Needed> = Vec::new();
    let mut add = |file: &str, loader: &str, url: Option<String>| {
        let Some(kind) = kind_of_loader(loader) else { return };
        let file = file.rsplit(['/', '\\']).next().unwrap_or(file).to_owned();
        match out.iter_mut().find(|n| n.file == file) {
            Some(known) => {
                if known.url.is_none() {
                    known.url = url;
                }
            }
            None => out.push(Needed { file, kind, url }),
        }
    };
    if let Some(nodes) = workflow.get("nodes").and_then(Value::as_array) {
        for node in nodes {
            let loader = node.get("type").and_then(Value::as_str).unwrap_or_default();
            // ComfyUI's templates: `properties.models: [{name, url, directory}]`.
            let given: Vec<(String, String)> = node
                .pointer("/properties/models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| Some((m.get("name")?.as_str()?.to_owned(), m.get("url")?.as_str()?.to_owned())))
                .collect();
            for value in node.get("widgets_values").and_then(Value::as_array).into_iter().flatten() {
                if let Some(file) = value.as_str().filter(|s| is_model_file(s)) {
                    let url = given.iter().find(|(name, _)| name == file || file.ends_with(name.as_str())).map(|(_, u)| u.clone());
                    add(file, loader, url);
                }
            }
        }
    } else if let Some(nodes) = workflow.as_object() {
        for node in nodes.values() {
            let loader = node.get("class_type").and_then(Value::as_str).unwrap_or_default();
            for value in node.get("inputs").and_then(Value::as_object).into_iter().flat_map(|o| o.values()) {
                if let Some(file) = value.as_str().filter(|s| is_model_file(s)) {
                    add(file, loader, None);
                }
            }
        }
    }
    out
}

/// `https://huggingface.co/<owner>/<repo>/resolve/<rev>/<path>` → (repo, path).
fn hugging_face(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://huggingface.co/")?;
    let mut parts = rest.splitn(5, '/');
    let (owner, name, verb, _rev, path) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    (verb == "resolve" || verb == "blob").then(|| (format!("{owner}/{name}"), path.split('?').next().unwrap_or(path).to_owned()))
}

/// What to search for a file: its name, then shorter and shorter beginnings of it.
fn queries(file: &str) -> Vec<String> {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let words: Vec<&str> = stem.split(['_', '-', ' ']).filter(|w| !w.is_empty()).collect();
    let mut out = vec![stem.to_owned()];
    for keep in (2..words.len()).rev() {
        let q = words[..keep].join("_");
        if q.len() >= 4 && !out.contains(&q) {
            out.push(q);
        }
    }
    out.truncate(5);
    out
}

/// Where a file is found: its repository and its path there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub repo: String,
    pub file: RepoFile,
}

/// Finds a repository holding exactly `file` (ComfyUI's own publisher first).
pub async fn find(needed: &Needed) -> Result<Source, String> {
    if let Some((repo, path)) = needed.url.as_deref().and_then(hugging_face) {
        let files = fetch::files_of(&repo, &path).await?;
        if let Some(file) = files.into_iter().next() {
            return Ok(Source { repo, file });
        }
    }
    let mut repos: Vec<String> = Vec::new();
    let first_word = needed.file.split(['_', '-', '.']).next().unwrap_or_default().to_owned();
    if first_word.len() >= 2 {
        repos.extend(fetch::search(&first_word, Some("Comfy-Org"), 10).await.unwrap_or_default());
    }
    for query in queries(&needed.file) {
        for repo in fetch::search(&query, None, 8).await.unwrap_or_default() {
            if !repos.contains(&repo) {
                repos.push(repo);
            }
        }
        if repos.len() >= 24 {
            break;
        }
    }
    // The other formats run code when they are loaded: never from a publisher found by name alone.
    let lower = needed.file.to_lowercase();
    if ![".safetensors", ".sft", ".gguf"].iter().any(|x| lower.ends_with(x)) {
        repos.retain(|r| r.starts_with("Comfy-Org/"));
    }
    for repo in repos.iter().take(24) {
        let Ok(tree) = fetch::tree(repo).await else { continue };
        if let Some(file) = tree.into_iter().find(|f| f.path.rsplit('/').next() == Some(needed.file.as_str()) && !f.sha256.is_empty()) {
            return Ok(Source { repo: repo.clone(), file });
        }
    }
    Err(format!("{}: not found on Hugging Face - add it by hand to the {} folder", needed.file, needed.kind))
}

/// The folder a kind of model goes in: the shared one ComfyUI reads (kept across its updates),
/// else ComfyUI's own.
pub fn folder_for(config: &VideoConfig, kind: &str) -> PathBuf {
    let roots = crate::studio::model_roots(config);
    let alias = |k: &str| k == kind || (kind == "diffusion_models" && k == "unet") || (kind == "text_encoders" && k == "clip");
    // Of those folders, the one that already holds the most of that kind (where the user keeps
    // them); a shared one before ComfyUI's own, which a new version of ComfyUI leaves behind.
    let own = Path::new(&config.comfy_dir).join("models");
    let count = |dir: &Path| std::fs::read_dir(dir).map(|e| e.flatten().filter(|f| is_model_file(&f.file_name().to_string_lossy())).count()).unwrap_or(0);
    roots
        .iter()
        .filter(|(k, _)| alias(k))
        .max_by_key(|(_, dir)| (count(dir), !dir.starts_with(&own)))
        .map(|(_, p)| p.clone())
        .unwrap_or_else(|| own.join(kind))
}

/// The files present in ComfyUI's model folders (their names).
pub fn present(config: &VideoConfig) -> Vec<String> {
    crate::studio::models(config).into_iter().flat_map(|g| g.files).collect()
}

/// What a workflow lacks, with where each file would come from and its size.
pub async fn missing(config: &VideoConfig, workflow: &str) -> Result<Vec<po_wire::StudioSourceInfo>, String> {
    let path = crate::video::workflow_file(config, workflow);
    let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?).map_err(|e| e.to_string())?;
    let present = present(config);
    let mut out = Vec::new();
    for needed in needed(&value).into_iter().filter(|n| !present.iter().any(|p| p.eq_ignore_ascii_case(&n.file))) {
        let folder = folder_for(config, needed.kind).display().to_string();
        out.push(match find(&needed).await {
            Ok(source) => po_wire::StudioSourceInfo { file: needed.file, kind: needed.kind.into(), folder, repo: Some(source.repo), path: Some(source.file.path), bytes: source.file.size, error: None },
            Err(error) => po_wire::StudioSourceInfo { file: needed.file, kind: needed.kind.into(), folder, repo: None, path: None, bytes: 0, error: Some(error) },
        });
    }
    Ok(out)
}

static TASK: Mutex<Option<po_wire::EngineTaskInfo>> = Mutex::new(None);

/// How the download of a workflow's models goes.
pub fn task() -> Option<po_wire::EngineTaskInfo> {
    TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn update(change: impl FnOnce(&mut po_wire::EngineTaskInfo)) {
    if let Some(t) = TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        change(t);
    }
}

/// Downloads, in the background, every model a workflow lacks that was found - or, with
/// `given` (a file it names and an address the user gave), that file from there.
pub fn start_fetch(workflow: String, given: Option<(String, String)>) -> Result<(), String> {
    let config = crate::video::load_config().ok_or("ComfyUI is not set up on this PC")?;
    {
        let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err("a download of models is already running".into());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "studio-models".into(), stage: "searching".into(), folder: workflow.clone(), ..Default::default() });
    }
    tokio::spawn(async move {
        let outcome = match given {
            Some((file, url)) => fetch_given(&config, &workflow, &file, &url).await.map(|()| 1),
            None => fetch_all(&config, &workflow).await,
        };
        update(|t| match outcome {
            Ok(count) => {
                t.stage = "done".into();
                t.folder = format!("{workflow}: {count} model(s)");
            }
            Err(error) => {
                t.stage = "failed".into();
                t.error = Some(error);
            }
        });
    });
    Ok(())
}

/// One file from the address the user gave: checked when it is on Hugging Face.
async fn fetch_given(config: &VideoConfig, workflow: &str, file: &str, url: &str) -> Result<(), String> {
    let path = crate::video::workflow_file(config, workflow);
    let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?).map_err(|e| e.to_string())?;
    let needed = needed(&value).into_iter().find(|n| n.file.eq_ignore_ascii_case(file)).ok_or_else(|| format!("{workflow} does not use {file}"))?;
    let folder = folder_for(config, needed.kind);
    update(|t| {
        t.stage = "downloading".into();
        t.folder = needed.file.clone();
    });
    if let Some((repo, path)) = hugging_face(url) {
        fetch::download_into(&repo, &path, &folder, &|done, total| update(|t| (t.done_bytes, t.total_bytes) = (done, total))).await?;
        return Ok(());
    }
    let sha = fetch::download_url(url, &folder.join(&needed.file), &|done, total| update(|t| (t.done_bytes, t.total_bytes) = (done, total))).await?;
    update(|t| t.error = Some(format!("not on Hugging Face: no published checksum to compare; SHA-256 {sha}")));
    Ok(())
}

async fn fetch_all(config: &VideoConfig, workflow: &str) -> Result<usize, String> {
    let list = missing(config, workflow).await?;
    let found: Vec<_> = list.iter().filter(|s| s.repo.is_some()).collect();
    if found.is_empty() {
        return Err(list.iter().filter_map(|s| s.error.clone()).next().unwrap_or_else(|| "nothing is missing".into()));
    }
    let total: u64 = found.iter().map(|s| s.bytes).sum();
    update(|t| {
        t.stage = "downloading".into();
        t.total_bytes = total;
    });
    let mut before = 0u64;
    for source in &found {
        let repo = source.repo.clone().unwrap_or_default();
        let path = source.path.clone().unwrap_or_default();
        update(|t| t.folder = source.file.clone());
        let base = before;
        fetch::download_into(&repo, &path, Path::new(&source.folder), &|done, _| update(|t| t.done_bytes = base + done)).await?;
        before += source.bytes;
    }
    let missed: Vec<String> = list.iter().filter(|s| s.repo.is_none()).map(|s| s.file.clone()).collect();
    if !missed.is_empty() {
        return Err(format!("downloaded {}, not found: {}", found.len(), missed.join(", ")));
    }
    Ok(found.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Each model file goes with its loader's folder; the address a template gives is kept.
    #[test]
    fn a_workflow_says_which_models_and_where() {
        let workflow = json!({"nodes": [
            {"type": "UnetLoaderGGUF", "widgets_values": ["Wan-HIGH_Q4KM.gguf"]},
            {"type": "VAELoader", "widgets_values": ["wan_2.1_vae.safetensors"],
             "properties": {"models": [{"name": "wan_2.1_vae.safetensors", "url": "https://huggingface.co/Comfy-Org/Wan_2.1_ComfyUI_repackaged/resolve/main/split_files/vae/wan_2.1_vae.safetensors?download=true", "directory": "vae"}]}},
            {"type": "LoraLoaderModelOnly", "widgets_values": ["sub\\lightx2v.safetensors", 1.0]},
            {"type": "CLIPTextEncode", "widgets_values": ["a cat.safetensors on a mat"]},
        ]});
        let list = needed(&workflow);
        assert_eq!(list.len(), 3, "the text of a prompt is not a model");
        assert_eq!(list[0].kind, "diffusion_models");
        assert_eq!(list[1].kind, "vae");
        assert_eq!(hugging_face(list[1].url.as_deref().unwrap()), Some(("Comfy-Org/Wan_2.1_ComfyUI_repackaged".into(), "split_files/vae/wan_2.1_vae.safetensors".into())));
        assert_eq!(list[2].file, "lightx2v.safetensors");
        assert_eq!(queries("wan2.2_i2v_lightx2v_4steps_lora_v1_high_noise.safetensors")[0], "wan2.2_i2v_lightx2v_4steps_lora_v1_high_noise");
    }

    /// On Hugging Face (network): the user's real workflow models are all found, exactly.
    #[tokio::test]
    #[ignore]
    async fn real_models_are_found_on_hugging_face() {
        for (file, kind) in [
            ("wan_2.1_vae.safetensors", "vae"),
            ("wan2.2_i2v_lightx2v_4steps_lora_v1_high_noise.safetensors", "loras"),
            ("umt5_xxl_fp8_e4m3fn_scaled.safetensors", "text_encoders"),
        ] {
            let source = find(&Needed { file: file.into(), kind, url: None }).await.unwrap_or_else(|e| panic!("{e}"));
            assert!(source.file.path.ends_with(file), "{file} in {}", source.repo);
            assert_eq!(source.file.sha256.len(), 64);
            eprintln!("{file} -> {}:{} ({} MB)", source.repo, source.file.path, source.file.size / 1_000_000);
        }
    }
}

#[cfg(test)]
mod probe {
    /// `PO_TEST_FIND=<file>`: where Po finds it (or why not).
    #[tokio::test]
    #[ignore]
    async fn find_one() {
        let Ok(file) = std::env::var("PO_TEST_FIND") else { return };
        let found = super::find(&super::Needed { file, kind: "diffusion_models", url: None }).await;
        eprintln!("FOUND {:?}", found.map(|s| format!("{}:{}", s.repo, s.file.path)));
    }
}
