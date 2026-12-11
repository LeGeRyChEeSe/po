//! Video generation, native to Po, through ComfyUI on this PC.
//!
//! The model asks with the `generate` tool (the user always confirms it). Nothing runs during the
//! model's turn: the generation is a job of its own, started once the turn is over, that
//! survives the session. It pauses the local engine (`po hold`), waits until the card is truly
//! free, starts ComfyUI, sends the workflow with the prompt and the image, waits for the video,
//! frees ComfyUI's memory and stops it, then starts the model that ran again (`po release`).
//! The session is told when it is over, with the video's path, and shows it.
//!
//! The setup (`%APPDATA%\po\video.toml`): where ComfyUI is, the Python that runs it, its output
//! folder, the workflows, and the card it uses.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoConfig {
    /// ComfyUI's folder (the one holding `main.py`).
    pub comfy_dir: String,
    /// The Python that runs it (its virtual environment's).
    pub python: String,
    /// Where it writes the videos.
    pub output_dir: String,
    /// The workflows (ComfyUI JSON, as saved from its interface or as API).
    pub workflows_dir: String,
    /// The one used when none is named.
    pub default_workflow: Option<String>,
    /// `CUDA_VISIBLE_DEVICES` for ComfyUI.
    pub cuda_device: Option<String>,
    /// Part of the card's name ComfyUI uses (`4070`): it must be free before a generation.
    pub gpu: Option<String>,
    /// More arguments for `main.py`.
    pub extra_args: Vec<String>,
    pub port: Option<u16>,
    /// A generation longer than this is given up (seconds).
    pub timeout_secs: Option<u64>,
    /// The card counts as free under this much used memory (MiB).
    pub max_used_mib: Option<u64>,
    /// The ComfyUI used before Po's (its folder and Python), to go back to it.
    pub outside_comfy_dir: Option<String>,
    /// MMAudio's model for the sounds (a file of the mmaudio folder), and its guidance.
    pub audio_model: Option<String>,
    pub audio_cfg: Option<f32>,
    pub outside_python: Option<String>,
}

impl VideoConfig {
    fn port(&self) -> u16 {
        self.port.unwrap_or(8188)
    }

    pub(crate) fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port())
    }
}

pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PO_VIDEO_CONFIG") {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("po").join("video.toml"))
}

/// Tests that point `PO_VIDEO_CONFIG` elsewhere take this first.
#[cfg(test)]
pub static TEST_CONFIG: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn load_config() -> Option<VideoConfig> {
    toml::from_str(&std::fs::read_to_string(config_path()?).ok()?).ok()
}

/// Where a workflow being made waits, tried with `generate` before it joins the Studio.
pub const DRAFTS: &str = "drafts";

/// A workflow's file by its name: the Studio's, else the draft of that name (`drafts/` or not).
pub fn workflow_file(config: &VideoConfig, name: &str) -> PathBuf {
    let dir = Path::new(&config.workflows_dir);
    let name = name.replace('\\', "/");
    let own = dir.join(format!("{name}.json"));
    if own.is_file() {
        return own;
    }
    let draft = dir.join(DRAFTS).join(format!("{}.json", name.trim_start_matches(&format!("{DRAFTS}/"))));
    if draft.is_file() { draft } else { own }
}

/// The workflows being made: `drafts/<name>`, and whether each needs an image.
pub fn drafts(config: &VideoConfig) -> Vec<(String, bool)> {
    let dir = Path::new(&config.workflows_dir).join(DRAFTS);
    list_in(&dir).into_iter().map(|(n, image)| (format!("{DRAFTS}/{n}"), image)).collect()
}

/// The workflows of the setup: their names, and whether each needs an image (image to video).
pub fn workflows(config: &VideoConfig) -> Vec<(String, bool)> {
    list_in(Path::new(&config.workflows_dir))
}

fn list_in(dir: &Path) -> Vec<(String, bool)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(String, bool)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let workflow: Value = serde_json::from_str(&text).ok()?;
            Some((e.path().file_stem()?.to_string_lossy().into_owned(), needs_image(&workflow)))
        })
        .collect();
    out.sort();
    out
}

/// A workflow that loads an image is an image-to-video one.
pub fn needs_image(workflow: &Value) -> bool {
    nodes(workflow).iter().any(|(_, kind, _)| kind == "LoadImage")
}

/// A node's mode in the interface format: 0 runs, 2 is muted, 4 is bypassed (its inputs pass
/// through to what it feeds).
fn mode(node: &Value) -> i64 {
    node.get("mode").and_then(Value::as_i64).unwrap_or(0)
}

/// The workflow can start from an image without needing one: its image loader is bypassed until
/// an image is given (ComfyUI's text-or-image templates).
pub fn takes_image(workflow: &Value) -> bool {
    crate::subgraph::flatten(workflow).get("nodes").and_then(Value::as_array).into_iter().flatten().any(|n| mode(n) == 4 && n.get("type").and_then(Value::as_str) == Some("LoadImage"))
}

/// `(id, class, node)` of every node, whatever the format (interface or API).
fn nodes(workflow: &Value) -> Vec<(String, String, Value)> {
    let workflow = &crate::subgraph::flatten(workflow);
    match workflow.get("nodes").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .filter(|n| mode(n) == 0)
            .filter_map(|n| Some((n.get("id")?.to_string(), n.get("type")?.as_str()?.to_owned(), n.clone())))
            .collect(),
        None => workflow
            .as_object()
            .map(|o| o.iter().filter_map(|(id, n)| Some((id.clone(), n.get("class_type")?.as_str()?.to_owned(), n.clone()))).collect())
            .unwrap_or_default(),
    }
}

/// What ComfyUI itself says of every node it has (`/object_info`): the names of their widgets, in
/// order, `""` for the slot the interface adds after a seed (`control_after_generate`). Learned
/// before each generation, so that any workflow, whatever its nodes, is converted.
static LEARNED: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<String>>>> = std::sync::Mutex::new(None);

/// The choices ComfyUI offers for an input (its model files, by their names there): "class/input".
static CHOICES: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<String>>>> = std::sync::Mutex::new(None);

/// A model a workflow names by its file alone (`lightning.safetensors`) where ComfyUI has it in a
/// subfolder (`qwen-image-lightning/lightning.safetensors`): ComfyUI's own name is put in.
fn match_model_names(api: &mut serde_json::Map<String, Value>) {
    let choices = CHOICES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(choices) = choices.as_ref() else { return };
    for node in api.values_mut() {
        let class = node.get("class_type").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else { continue };
        for (name, value) in inputs.iter_mut() {
            let Some(given) = value.as_str() else { continue };
            let Some(offered) = choices.get(&format!("{class}/{name}")) else { continue };
            if offered.iter().any(|o| o == given) {
                continue;
            }
            let bare = given.rsplit(['/', '\\']).next().unwrap_or(given);
            if let Some(found) = offered.iter().find(|o| o.rsplit(['/', '\\']).next() == Some(bare)) {
                *value = json!(found);
            }
        }
    }
}

/// Where the nodes ComfyUI had at its last start are kept: a workflow is checked against them
/// before a generation pauses the engine and starts ComfyUI for nothing.
fn known_nodes_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PO_COMFY_NODES") {
        return Some(PathBuf::from(path));
    }
    dirs::config_dir().map(|d| d.join("po").join("comfy-nodes.json"))
}

fn remember_nodes(config: &VideoConfig, mut nodes: Vec<String>) {
    nodes.sort();
    if let Some(path) = known_nodes_path() {
        let _ = std::fs::write(path, json!({"comfy_dir": config.comfy_dir, "nodes": nodes}).to_string());
    }
}

/// What ComfyUI said of the nodes whose name holds `name` (at its last start): each one's inputs,
/// their types and the values a choice accepts - what a workflow must give them.
pub fn node_info(name: &str) -> Result<Value, String> {
    let path = known_nodes_path().map(|p| p.with_file_name("comfy-object-info.json")).ok_or("no data folder")?;
    let text = std::fs::read_to_string(&path).map_err(|_| "ComfyUI has not run with Po yet: a first generation tells its nodes".to_owned())?;
    let info: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let classes = info.as_object().ok_or("unreadable")?;
    let wanted = name.to_lowercase();
    let mut found: Vec<(&String, &Value)> = classes.iter().filter(|(c, _)| c.to_lowercase() == wanted).collect();
    if found.is_empty() {
        found = classes.iter().filter(|(c, _)| c.to_lowercase().contains(&wanted)).take(8).collect();
    }
    if found.is_empty() {
        return Err(format!("no node of ComfyUI's has {name} in its name"));
    }
    let shown: Vec<Value> = found
        .into_iter()
        .map(|(class, node)| {
            let mut inputs = serde_json::Map::new();
            for part in ["required", "optional"] {
                for (input, spec) in node.pointer(&format!("/input/{part}")).and_then(Value::as_object).into_iter().flatten() {
                    let kind = spec.get(0);
                    let choices: Vec<Value> = kind.and_then(Value::as_array).or_else(|| spec.get(1).and_then(|o| o.get("options")).and_then(Value::as_array)).cloned().unwrap_or_default();
                    let mut said = json!({"part": part});
                    match kind {
                        Some(Value::String(t)) => said["type"] = json!(t),
                        Some(Value::Array(_)) => said["type"] = json!("COMBO"),
                        _ => {}
                    }
                    if !choices.is_empty() {
                        said["values"] = json!(choices.iter().take(40).collect::<Vec<_>>());
                        if choices.len() > 40 {
                            said["more_values"] = json!(choices.len() - 40);
                        }
                    }
                    if let Some(default) = spec.get(1).and_then(|o| o.get("default")) {
                        said["default"] = default.clone();
                    }
                    inputs.insert(input.clone(), said);
                }
            }
            json!({"node": class, "inputs": inputs, "outputs": node.get("output"), "category": node.get("category")})
        })
        .collect();
    Ok(json!(shown))
}

/// The nodes of `workflow` ComfyUI does not have (by what it had at its last start), each with
/// the names it has that come closest - what a mistyped or invented name was meant to be. Nodes
/// Po adds itself (their pack is known) are not counted. Empty when unknown.
pub fn unknown_nodes(config: &VideoConfig, workflow: &Value) -> Vec<(String, Vec<String>)> {
    let Some(known) = known_nodes_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return Vec::new() };
    if known.get("comfy_dir").and_then(Value::as_str) != Some(config.comfy_dir.as_str()) {
        return Vec::new();
    }
    let names: Vec<String> = known.get("nodes").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    if names.is_empty() {
        return Vec::new();
    }
    let words = |name: &str| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut word = String::new();
        for c in name.chars() {
            if ((c.is_uppercase() && !word.chars().last().is_some_and(char::is_uppercase)) || !c.is_alphanumeric()) && !word.is_empty() {
                out.push(std::mem::take(&mut word).to_lowercase());
            }
            if c.is_alphanumeric() {
                word.push(c);
            }
        }
        if !word.is_empty() {
            out.push(word.to_lowercase());
        }
        out
    };
    let mut missing: Vec<(String, Vec<String>)> = Vec::new();
    for (_, kind, _) in nodes(workflow) {
        if matches!(kind.as_str(), "Note" | "MarkdownNote" | "Reroute" | "PrimitiveNode") || names.contains(&kind) || NODE_PACKS.iter().any(|(prefix, _, _)| kind.contains(prefix)) || missing.iter().any(|(k, _)| *k == kind) {
            continue;
        }
        let wanted = words(&kind);
        let mut scored: Vec<(usize, &String)> = names
            .iter()
            .map(|n| (words(n).iter().filter(|w| wanted.contains(w)).count(), n))
            .filter(|(score, _)| *score >= 2 || (*score == 1 && wanted.len() == 1))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
        missing.push((kind, scored.into_iter().take(4).map(|(_, n)| n.clone()).collect()));
    }
    missing
}

/// The nodes a workflow uses that ComfyUI does not have, and the names that come close.
fn unknown_said(workflow: &str, unknown: &[(String, Vec<String>)]) -> String {
    let said: Vec<String> = unknown
        .iter()
        .map(|(kind, close)| if close.is_empty() { format!("{kind} (no node of a close name)") } else { format!("{kind} (close: {})", close.join(", ")) })
        .collect();
    format!("{workflow} uses nodes ComfyUI does not have: {} - use ComfyUI's own names (and their inputs), then try again", said.join("; "))
}

/// Learns the widgets of every node from ComfyUI's `/object_info`.
pub fn learn_widgets(info: &Value) {
    let Some(classes) = info.as_object() else { return };
    let mut learned = std::collections::HashMap::new();
    let mut choices = std::collections::HashMap::new();
    for (class, node) in classes {
        let mut names = Vec::new();
        for part in ["required", "optional"] {
            let order: Vec<String> = node.pointer(&format!("/input_order/{part}")).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            for name in order {
                let Some(spec) = node.pointer(&format!("/input/{part}/{name}")).and_then(Value::as_array) else { continue };
                let kind = spec.first();
                let widget = match kind {
                    Some(Value::Array(_)) => true,
                    // `COMFY_DYNAMICCOMBO_V3` and the like: a choice too (ComfyUI 0.4x).
                    Some(Value::String(t)) => matches!(t.as_str(), "INT" | "FLOAT" | "STRING" | "BOOLEAN") || t.contains("COMBO"),
                    _ => false,
                };
                if !widget {
                    continue;
                }
                names.push(name.clone());
                let control = spec.get(1).and_then(|c| c.get("control_after_generate")).and_then(Value::as_bool).unwrap_or(false);
                if control || (kind.and_then(Value::as_str) == Some("INT") && matches!(name.as_str(), "seed" | "noise_seed")) {
                    names.push(String::new());
                }
            }
        }
        learned.insert(class.clone(), names);
        for part in ["required", "optional"] {
            for (name, spec) in node.pointer(&format!("/input/{part}")).and_then(Value::as_object).into_iter().flatten() {
                let list = spec.get(0).and_then(Value::as_array).or_else(|| spec.get(1).and_then(|o| o.get("options")).and_then(Value::as_array));
                let files: Vec<String> = list.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                if !files.is_empty() {
                    choices.insert(format!("{class}/{name}"), files);
                }
            }
        }
    }
    *LEARNED.lock().unwrap_or_else(|e| e.into_inner()) = Some(learned);
    *CHOICES.lock().unwrap_or_else(|e| e.into_inner()) = Some(choices);
}

/// The names of a node's widgets, in order, for the interface format (its values carry no names):
/// what ComfyUI said, else what Po knows of the common nodes.
fn widget_names(kind: &str) -> Option<Vec<String>> {
    if let Some(names) = LEARNED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|l| l.get(kind)) {
        return Some(names.clone());
    }
    known_widgets(kind).map(|n| n.iter().map(|s| (*s).to_owned()).collect())
}

fn known_widgets(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "LoadImage" => &["image"],
        "UnetLoaderGGUF" => &["unet_name"],
        "UNETLoader" => &["unet_name", "weight_dtype"],
        "CLIPLoader" => &["clip_name", "type"],
        "CLIPLoaderGGUF" => &["clip_name", "type"],
        "VAELoader" => &["vae_name"],
        "CLIPTextEncode" => &["text"],
        "WanImageToVideo" | "Wan22ImageToVideoLatent" => &["width", "height", "length", "batch_size"],
        "EmptyHunyuanLatentVideo" => &["width", "height", "length", "batch_size"],
        "CreateVideo" => &["fps"],
        "SaveVideo" => &["filename_prefix", "format", "codec"],
        "VAEDecode" => &[],
        "ModelSamplingSD3" => &["shift"],
        "LoraLoaderModelOnly" => &["lora_name", "strength_model"],
        // `control_after_generate` (index 2) is the interface's, not a value of the node.
        "KSamplerAdvanced" => &["add_noise", "noise_seed", "", "steps", "cfg", "sampler_name", "scheduler", "start_at_step", "end_at_step", "return_with_leftover_noise"],
        "KSampler" => &["seed", "", "steps", "cfg", "sampler_name", "scheduler", "denoise"],
        _ => return None,
    })
}

/// The workflow as ComfyUI's API takes it, with the prompt, the negative one, the image, the
/// output prefix and a new seed put in.
#[cfg(test)]
pub fn api_prompt(workflow: &Value, prompt: &str, negative: Option<&str>, image: Option<&str>, prefix: &str, seed: u64) -> Result<Value, String> {
    api_prompt_with(workflow, prompt, negative, image, prefix, seed, None, None, &Tuning::default())
}

/// [`api_prompt`] with a size (rounded to 16 pixels) and a length in seconds put in.
#[allow(clippy::too_many_arguments)]
pub fn api_prompt_with(
    workflow: &Value,
    prompt: &str,
    negative: Option<&str>,
    image: Option<&str>,
    prefix: &str,
    seed: u64,
    size: Option<(u32, u32)>,
    seconds: Option<f32>,
    tuning: &Tuning,
) -> Result<Value, String> {
    let mut api = api_prompt_raw(workflow, prompt, negative, image, prefix, tuning.seed.unwrap_or(seed))?;
    let fps = tuning.fps.or(settings(workflow).fps).unwrap_or(16.0);
    if let Some(nodes) = api.as_object_mut() {
        tune(nodes, tuning);
    }
    if let Some(nodes) = api.as_object_mut() {
        for node in nodes.values_mut() {
            let kind = node.get("class_type").and_then(Value::as_str).unwrap_or("").to_owned();
            let image = LATENT_IMAGE.contains(&kind.as_str());
            if !LATENT_VIDEO.contains(&kind.as_str()) && !image {
                continue;
            }
            let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else { continue };
            if image {
                if let Some((w, h)) = size {
                    inputs.insert("width".into(), json!((w / 16).max(1) * 16));
                    inputs.insert("height".into(), json!((h / 16).max(1) * 16));
                }
                continue;
            }
            if let Some((w, h)) = size {
                inputs.insert("width".into(), json!((w / 16).max(1) * 16));
                inputs.insert("height".into(), json!((h / 16).max(1) * 16));
            }
            if let Some(seconds) = seconds {
                inputs.insert("length".into(), json!(frames_for(seconds, fps)));
            }
        }
    }
    Ok(api)
}

fn api_prompt_raw(workflow: &Value, prompt: &str, negative: Option<&str>, image: Option<&str>, prefix: &str, seed: u64) -> Result<Value, String> {
    let flat = crate::subgraph::flatten(workflow);
    let workflow = &flat;
    let mut api = serde_json::Map::new();
    // Which text node feeds a `positive` input, which a `negative` one.
    let mut positive_nodes = Vec::new();
    let mut negative_nodes = Vec::new();
    if let Some(list) = workflow.get("nodes").and_then(Value::as_array) {
        let links: std::collections::HashMap<i64, (i64, i64, String)> = workflow
            .get("links")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|x| {
                        // [id, origin, origin_slot, target, target_slot, type] or an object.
                        match x {
                            Value::Array(a) => Some((a.first()?.as_i64()?, (a.get(1)?.as_i64()?, a.get(2)?.as_i64()?, a.get(5).and_then(Value::as_str).unwrap_or("").to_owned()))),
                            Value::Object(o) => Some((
                                o.get("id")?.as_i64()?,
                                (o.get("origin_id")?.as_i64()?, o.get("origin_slot")?.as_i64()?, o.get("type").and_then(Value::as_str).unwrap_or("").to_owned()),
                            )),
                            _ => None,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A bypassed image loader runs when an image is given: the workflow then starts from it.
        let runs = |n: &Value| match mode(n) {
            0 => true,
            4 => image.is_some() && n.get("type").and_then(Value::as_str) == Some("LoadImage"),
            _ => false,
        };
        let by_id: std::collections::HashMap<i64, &Value> = list.iter().filter_map(|n| Some((n.get("id")?.as_i64()?, n))).collect();
        // Where a link truly comes from: through a bypassed node, from its input of the same
        // type; from a muted node, from nowhere.
        let resolve = |link: i64| -> Option<(i64, i64)> {
            let mut current = links.get(&link)?.clone();
            for _ in 0..32 {
                let (origin, slot, kind) = &current;
                let node = by_id.get(origin)?;
                if runs(node) {
                    return Some((*origin, *slot));
                }
                if mode(node) != 4 {
                    return None;
                }
                let through = node.get("inputs").and_then(Value::as_array).into_iter().flatten().find(|i| i.get("type").and_then(Value::as_str) == Some(kind.as_str()))?;
                current = links.get(&through.get("link")?.as_i64()?)?.clone();
            }
            None
        };
        for node in list {
            let kind = node.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "Note" | "MarkdownNote" | "Reroute") || !runs(node) {
                continue;
            }
            let id = node.get("id").map(Value::to_string).ok_or("a node without id")?;
            let names = widget_names(kind).ok_or_else(|| format!("the workflow uses a node ComfyUI does not have: {kind} (its node pack is missing)"))?;
            let mut inputs = serde_json::Map::new();
            for input in node.get("inputs").and_then(Value::as_array).into_iter().flatten() {
                let Some(link) = input.get("link").and_then(Value::as_i64) else { continue };
                let Some((origin, slot)) = resolve(link) else { continue };
                let name = input.get("name").and_then(Value::as_str).unwrap_or("");
                inputs.insert(name.to_owned(), json!([origin.to_string(), slot]));
                if name == "positive" {
                    positive_nodes.push(origin.to_string());
                } else if name == "negative" {
                    negative_nodes.push(origin.to_string());
                }
            }
            let values = node.get("widgets_values").and_then(Value::as_array).cloned().unwrap_or_default();
            for (name, value) in names.iter().zip(values) {
                // A widget turned into a linked input keeps a stale value: the link wins.
                if !name.is_empty() && !inputs.contains_key(name) {
                    inputs.insert(name.clone(), value);
                }
            }
            api.insert(id, json!({"class_type": kind, "inputs": inputs}));
        }
    } else {
        api = workflow.as_object().cloned().ok_or("not a ComfyUI workflow")?;
        for (id, node) in &api {
            for (name, value) in node.get("inputs").and_then(Value::as_object).into_iter().flatten() {
                if let Some(origin) = value.as_array().and_then(|a| a.first()).and_then(Value::as_str) {
                    if name == "positive" {
                        positive_nodes.push(origin.to_owned());
                    } else if name == "negative" {
                        negative_nodes.push(origin.to_owned());
                    }
                }
            }
            let _ = id;
        }
    }
    // What the user gives goes in.
    let mut first_sampler = true;
    for (id, node) in api.iter_mut() {
        let kind = node.get("class_type").and_then(Value::as_str).unwrap_or("").to_owned();
        let inputs = node.get_mut("inputs").and_then(Value::as_object_mut).ok_or("a node without inputs")?;
        match kind.as_str() {
            "CLIPTextEncode" if positive_nodes.contains(id) => {
                inputs.insert("text".into(), json!(prompt));
            }
            "CLIPTextEncode" if negative_nodes.contains(id) => {
                if let Some(negative) = negative {
                    inputs.insert("text".into(), json!(negative));
                }
            }
            "LoadImage" => match image {
                Some(image) => {
                    inputs.insert("image".into(), json!(image));
                }
                None => return Err("this workflow starts from an image: none was given".into()),
            },
            "SaveVideo" | "SaveAnimatedWEBP" | "VHS_VideoCombine" | "SaveImage" | "SaveAudio" | "SaveAudioMP3" => {
                inputs.insert("filename_prefix".into(), json!(prefix));
            }
            "KSamplerAdvanced" if first_sampler && inputs.get("add_noise").and_then(Value::as_str) == Some("enable") => {
                inputs.insert("noise_seed".into(), json!(seed));
                first_sampler = false;
            }
            "KSampler" => {
                inputs.insert("seed".into(), json!(seed));
            }
            _ => {}
        }
    }
    if positive_nodes.is_empty() {
        return Err("the workflow has no text node feeding a `positive` input: the prompt has nowhere to go".into());
    }
    match_model_names(&mut api);
    Ok(Value::Object(api))
}

/// What a generation is asked for: written by the tool, read by `po studio run`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Spec {
    pub prompt: String,
    pub negative: Option<String>,
    /// The image to start from (absolute path), for an image-to-video workflow.
    pub image: Option<String>,
    pub workflow: String,
    /// The size and the length asked for; the workflow's own otherwise.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub seconds: Option<f32>,
    /// A sound added after the video (MMAudio): what is heard, empty for the prompt itself.
    #[serde(default)]
    pub sound: Option<String>,
    /// Only a sound, added to this video already made.
    #[serde(default)]
    pub sound_only: Option<String>,
    /// Steps, guidance, seed, frame rate, models: what the user changed.
    #[serde(default)]
    pub tuning: Tuning,
}

/// A video workflow's own settings: its size, its length in frames, its frame rate, its steps
/// and guidance.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Settings {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frames: Option<u32>,
    pub fps: Option<f32>,
    pub steps: Option<u32>,
    pub cfg: Option<f32>,
}

/// What the user changes of a workflow for one generation, beyond size and length.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    /// The sampling steps (a two-pass workflow keeps the share of each pass).
    pub steps: Option<u32>,
    /// The guidance (CFG).
    pub cfg: Option<f32>,
    /// A fixed seed, to make the same again.
    pub seed: Option<u64>,
    /// The video's frames per second.
    pub fps: Option<f32>,
    /// Model files replaced by others of the same kind: (named in the workflow, used instead).
    pub models: Vec<(String, String)>,
}

const SAMPLERS: &[&str] = &["KSampler", "KSamplerAdvanced", "SamplerCustom"];

/// Puts the tuning in a converted workflow.
fn tune(api: &mut serde_json::Map<String, Value>, tuning: &Tuning) {
    for node in api.values_mut() {
        let class = node.get("class_type").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else { continue };
        // A model replaced: wherever the workflow names it (by its file alone, too).
        for (from, to) in &tuning.models {
            let bare = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_owned();
            for value in inputs.values_mut() {
                if value.as_str().is_some_and(|v| v == from || bare(v) == bare(from)) {
                    *value = json!(to);
                }
            }
        }
        if SAMPLERS.contains(&class.as_str()) {
            if let Some(cfg) = tuning.cfg
                && inputs.get("cfg").is_some_and(Value::is_number)
            {
                inputs.insert("cfg".into(), json!(cfg));
            }
            if let Some(steps) = tuning.steps
                && let Some(old) = inputs.get("steps").and_then(Value::as_u64).filter(|o| *o > 0)
            {
                // A pass of a two-pass sampling keeps its share of the steps.
                let scale = |v: u64| ((v as f64) * (steps as f64) / (old as f64)).round() as u64;
                if let Some(start) = inputs.get("start_at_step").and_then(Value::as_u64) {
                    inputs.insert("start_at_step".into(), json!(scale(start)));
                }
                if let Some(end) = inputs.get("end_at_step").and_then(Value::as_u64).filter(|e| *e < 1000) {
                    inputs.insert("end_at_step".into(), json!(scale(end)));
                }
                inputs.insert("steps".into(), json!(steps));
            }
        }
        if class == "CreateVideo"
            && let Some(fps) = tuning.fps
        {
            inputs.insert("fps".into(), json!(fps));
        }
    }
}

/// The latent video nodes, which carry the size and the length.
/// The latent image nodes, which carry an image's size.
const LATENT_IMAGE: &[&str] = &["EmptyLatentImage", "EmptySD3LatentImage", "EmptyFlux2LatentImage", "EmptyHunyuanImageLatent", "EmptyChromaRadianceLatentImage"];

const LATENT_VIDEO: &[&str] = &["WanImageToVideo", "Wan22ImageToVideoLatent", "EmptyHunyuanLatentVideo", "WanFirstLastFrameToVideo", "EmptyLTXVLatentVideo"];

pub fn settings(workflow: &Value) -> Settings {
    let mut out = Settings::default();
    for (_, kind, node) in nodes(workflow) {
        let value = |name: &str, index: usize| -> Option<f64> {
            node.pointer(&format!("/inputs/{name}")).and_then(Value::as_f64).or_else(|| node.get("widgets_values").and_then(|w| w.get(index)).and_then(Value::as_f64))
        };
        if LATENT_VIDEO.contains(&kind.as_str()) {
            out.width = value("width", 0).map(|v| v as u32);
            out.height = value("height", 1).map(|v| v as u32);
            out.frames = value("length", 2).map(|v| v as u32);
        } else if LATENT_IMAGE.contains(&kind.as_str()) {
            out.width = value("width", 0).map(|v| v as u32);
            out.height = value("height", 1).map(|v| v as u32);
        } else if SAMPLERS.contains(&kind.as_str()) && out.steps.is_none() {
            // The first sampler's: a KSampler's widgets are seed, its control, steps, cfg…; an
            // advanced one's add_noise, seed, its control, steps, cfg.
            let (steps_at, cfg_at) = if kind == "KSamplerAdvanced" { (3, 4) } else { (2, 3) };
            out.steps = value("steps", steps_at).map(|v| v as u32);
            out.cfg = value("cfg", cfg_at).map(|v| v as f32);
        } else if kind == "CreateVideo" {
            out.fps = value("fps", 0).map(|v| v as f32);
        }
    }
    out
}

/// Frames for a length in seconds: Wan takes 4k+1 of them.
pub fn frames_for(seconds: f32, fps: f32) -> u32 {
    let raw = (seconds.max(0.5) * fps).round() as u32;
    (raw / 4) * 4 + 1
}

pub(crate) fn say(line: impl AsRef<str>) {
    println!("{}", line.as_ref());
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().unwrap_or_default()
}

async fn comfy_up(config: &VideoConfig) -> bool {
    // A ComfyUI not started yet is told by the connection refused, not by the two seconds
    // Windows takes to give up on a closed local port (each generation asks once before
    // starting it, then every two seconds while it starts). An answer still has its 3 seconds.
    let Ok(client) = reqwest::Client::builder().connect_timeout(std::time::Duration::from_millis(300)).build() else { return false };
    client.get(format!("{}/system_stats", config.base())).timeout(std::time::Duration::from_secs(3)).send().await.is_ok_and(|r| r.status().is_success())
}

/// The memory used on the card ComfyUI takes (MiB), by `nvidia-smi`.
fn card_used_mib(config: &VideoConfig) -> Option<u64> {
    let mut command = std::process::Command::new("nvidia-smi");
    command.args(["--query-gpu=name,memory.used", "--format=csv,noheader,nounits"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let text = String::from_utf8_lossy(&command.output().ok()?.stdout).into_owned();
    let wanted = config.gpu.as_deref().unwrap_or("").to_lowercase();
    text.lines()
        .filter_map(|l| l.rsplit_once(',').map(|(name, used)| (name.trim().to_lowercase(), used.trim().parse::<u64>().ok())))
        .filter(|(name, _)| wanted.is_empty() || name.contains(&wanted))
        .filter_map(|(_, used)| used)
        .max()
}

/// What ComfyUI's error says, from its history's messages: the node that failed and its
/// exception's message - not the whole entry, whose inputs (an image's tensor printed out) hid
/// the message from Po and the user (2026-12-11).
fn error_said(messages: &Value) -> String {
    let errors: Vec<String> = messages
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m.get(0).and_then(Value::as_str) == Some("execution_error"))
        .filter_map(|m| m.get(1))
        .map(|e| {
            let field = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let node = match (field("node_type"), field("node_id")) {
                ("", _) => String::new(),
                (kind, "") => format!("{kind}: "),
                (kind, id) => format!("{kind} (node {id}): "),
            };
            let said = match (field("exception_type"), field("exception_message")) {
                (_, "") => "error".to_owned(),
                ("", message) => message.to_owned(),
                (kind, message) => format!("{message} ({kind})"),
            };
            format!("{node}{said}")
        })
        .collect();
    if errors.is_empty() { messages.to_string().chars().take(800).collect() } else { errors.join("; ").chars().take(1500).collect() }
}

/// Why ComfyUI refused a workflow: its message and each node's errors, not the whole answer.
fn refusal_said(answer: &Value) -> String {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let mut said: Vec<String> = Vec::new();
    let top = [text(answer.pointer("/error/message")), text(answer.pointer("/error/details"))].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(": ");
    if !top.is_empty() {
        said.push(top);
    }
    for (id, node) in answer.get("node_errors").and_then(Value::as_object).into_iter().flatten() {
        let kind = text(node.get("class_type"));
        for error in node.get("errors").and_then(Value::as_array).into_iter().flatten() {
            let what = [text(error.get("message")), text(error.get("details"))].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(": ");
            said.push(format!("{kind} (node {id}): {what}"));
        }
    }
    if said.is_empty() { answer.to_string().chars().take(600).collect() } else { said.join("; ").chars().take(1500).collect() }
}

/// The generation itself (`po studio run <spec>`): every step said as it goes; the engine is
/// started again whatever happens.
pub async fn run(spec_path: &str) -> Result<(), String> {
    let config = load_config().ok_or("no video setup (po studio setup)")?;
    let spec: Spec = serde_json::from_str(&std::fs::read_to_string(spec_path).map_err(|e| format!("{spec_path}: {e}"))?).map_err(|e| e.to_string())?;
    // Followed as it goes: the app shows where it stands.
    crate::studio_live::begin(&spec);
    // The engine pauses: the card is ComfyUI's for the time of the generation.
    say("1/6 pausing the local engine (po hold)");
    let began = std::time::Instant::now();
    let held = crate::background::hold(Some("video generation (ComfyUI)")).await;
    if let Err(why) = &held {
        say(format!("   the engine could not pause: {why}"));
    }
    let outcome = generate(&config, &spec).await;
    say("6/6 starting the model again (po release)");
    crate::studio_live::phase(6);
    if held.is_ok() {
        let _ = crate::background::release(None).await;
    }
    match outcome {
        Ok(path) => {
            // What made it, beside it: the Studio's gallery shows it.
            let about = json!({"prompt": spec.prompt, "negative": spec.negative, "workflow": spec.workflow, "image": spec.image, "sound": spec.sound, "seconds": began.elapsed().as_secs_f32()});
            let _ = std::fs::write(crate::studio::sidecar(&path), serde_json::to_string_pretty(&about).unwrap_or_default());
            crate::studio_live::finish(Ok(&path));
            say(format!("RESULT: {}", path.display()));
            Ok(())
        }
        Err(why) => {
            crate::studio_live::finish(Err(&why));
            Err(format!("video generation failed: {why}"))
        }
    }
}

async fn generate(config: &VideoConfig, spec: &Spec) -> Result<PathBuf, String> {
    // Out of memory is avoided before it can happen: the card must be free, nothing else loaded.
    say("2/6 waiting for the card to be free");
    crate::studio_live::phase(2);
    let limit = config.max_used_mib.unwrap_or(1500);
    let started = std::time::Instant::now();
    loop {
        match card_used_mib(config) {
            Some(used) if used <= limit => break,
            Some(used) if started.elapsed() > std::time::Duration::from_secs(120) => {
                return Err(format!("the card still has {used} MiB in use after 2 minutes: another model is loaded there - nothing was generated"));
            }
            None if started.elapsed() > std::time::Duration::from_secs(5) => break,
            _ => tokio::time::sleep(std::time::Duration::from_secs(3)).await,
        }
    }
    let loaded: Vec<String> = crate::running::loaded().await.into_iter().map(|m| format!("{} ({}, port {})", m.label, m.engine, m.port)).collect();
    if !loaded.is_empty() {
        return Err(format!("a model is still loaded ({}): nothing was generated", loaded.join(", ")));
    }
    // The nodes the workflow needs are added before ComfyUI starts: it loads them only then.
    ensure_nodes(config, spec).await?;
    say("3/6 starting ComfyUI");
    crate::studio_live::phase(3);
    let mut ours = None;
    if !comfy_up(config).await {
        ours = Some(start_comfy(config)?);
        let started = std::time::Instant::now();
        while !comfy_up(config).await {
            if started.elapsed() > std::time::Duration::from_secs(300) {
                stop_comfy(ours.take());
                return Err("ComfyUI did not answer within 5 minutes (see %APPDATA%\\po\\video\\comfy.log)".into());
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
    let result = match &spec.sound_only {
        Some(video) => {
            say("4/6 adding the sound (MMAudio)");
            crate::studio_live::phase(4);
            crate::sound::add(config, Path::new(video), spec).await
        }
        None => match submit_and_wait(config, spec).await {
            Ok(video) if spec.sound.is_some() => {
                say("4/6 adding the sound (MMAudio)");
                match crate::sound::add(config, &video, spec).await {
                    // The silent one goes: the video with its sound replaces it.
                    Ok(with_sound) => {
                        let _ = std::fs::remove_file(&video);
                        Ok(with_sound)
                    }
                    Err(why) => {
                        say(format!("   no sound: {why} - the video stays silent"));
                        Ok(video)
                    }
                }
            }
            other => other,
        },
    };
    say("5/6 freeing ComfyUI's memory");
    crate::studio_live::phase(5);
    let _ = client().post(format!("{}/free", config.base())).json(&json!({"unload_models": true, "free_memory": true})).send().await;
    stop_comfy(ours);
    result
}

/// The Studio uses a ComfyUI Po installed (`Some`), or the one used before Po's again (`None`).
pub fn use_comfy(managed: Option<(PathBuf, PathBuf)>) -> Result<(), String> {
    let mut config = load_config().unwrap_or_default();
    let ours = po_local::install::root();
    let is_ours = |dir: &str| Path::new(dir).starts_with(&ours);
    match managed {
        Some((comfy, python)) => {
            if !config.comfy_dir.is_empty() && !is_ours(&config.comfy_dir) {
                config.outside_comfy_dir = Some(config.comfy_dir.clone());
                config.outside_python = Some(config.python.clone());
            }
            config.comfy_dir = comfy.display().to_string();
            config.python = python.display().to_string();
        }
        None => {
            let (Some(dir), Some(python)) = (config.outside_comfy_dir.clone(), config.outside_python.clone()) else {
                return Err("no other ComfyUI known".into());
            };
            config.comfy_dir = dir;
            config.python = python;
        }
    }
    let path = config_path().ok_or("no data folder")?;
    std::fs::write(&path, toml::to_string_pretty(&config).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// ComfyUI's version in its folder (`comfyui_version.py`).
pub fn comfy_version(dir: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(dir).join("comfyui_version.py")).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix("__version__")).map(|v| v.trim_start_matches([' ', '=']).trim().trim_matches('"').to_owned())
}

/// The node packs Po knows how to add, by the node types they bring.
const NODE_PACKS: &[(&str, &str, &str)] = &[
    ("GGUF", "ComfyUI-GGUF", "https://github.com/city96/ComfyUI-GGUF"),
    ("VHS_", "ComfyUI-VideoHelperSuite", "https://github.com/Kosinkadink/ComfyUI-VideoHelperSuite"),
    ("MMAudio", "ComfyUI-MMAudio", "https://github.com/kijai/ComfyUI-MMAudio"),
];

/// The extra nodes a workflow needs, added to ComfyUI when missing (cloned, their requirements
/// installed with ComfyUI's own Python). Done while ComfyUI is stopped: it loads them at start.
async fn ensure_nodes(config: &VideoConfig, spec: &Spec) -> Result<(), String> {
    let mut kinds: Vec<String> = Vec::new();
    if spec.sound_only.is_none() {
        let file = workflow_file(config, &spec.workflow);
        let workflow: Value = serde_json::from_str(&std::fs::read_to_string(&file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        kinds = nodes(&workflow).into_iter().map(|(_, k, _)| k).collect();
    }
    // The sound's pass: MMAudio, and VideoHelperSuite to read the video again.
    if spec.sound.is_some() || spec.sound_only.is_some() {
        kinds.extend(["MMAudioSampler".to_owned(), "VHS_LoadVideoPath".to_owned()]);
    }
    let custom = Path::new(&config.comfy_dir).join("custom_nodes");
    for (marker, folder, repo) in NODE_PACKS {
        if !kinds.iter().any(|k| k.contains(marker)) {
            continue;
        }
        let present = std::fs::read_dir(&custom).map(|e| e.flatten().any(|d| d.file_name().to_string_lossy().eq_ignore_ascii_case(folder))).unwrap_or(false);
        if present {
            continue;
        }
        say(format!("   adding the {folder} nodes the workflow needs"));
        let target = custom.join(folder);
        let cloned = tokio::process::Command::new("git").args(["clone", "--depth", "1", repo]).arg(&target).output().await.map_err(|e| format!("git: {e}"))?;
        if !cloned.status.success() {
            return Err(format!("{folder}: {}", String::from_utf8_lossy(&cloned.stderr).trim()));
        }
        let requirements = target.join("requirements.txt");
        if requirements.is_file() {
            let installed = tokio::process::Command::new(&config.python).args(["-s", "-m", "pip", "install", "-r"]).arg(&requirements).output().await.map_err(|e| e.to_string())?;
            if !installed.status.success() {
                return Err(format!("{folder}: {}", String::from_utf8_lossy(&installed.stderr).lines().last().unwrap_or("").trim()));
            }
        }
    }
    Ok(())
}

fn start_comfy(config: &VideoConfig) -> Result<std::process::Child, String> {
    let log_dir = dirs::config_dir().ok_or("no data folder")?.join("po").join("video");
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    let log = std::fs::File::create(log_dir.join("comfy.log")).map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(&config.python);
    command
        .current_dir(&config.comfy_dir)
        .arg("main.py")
        .args(["--listen", "127.0.0.1", "--port", &config.port().to_string(), "--output-directory", &config.output_dir])
        .args(&config.extra_args)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // Its previews, which the app shows as the generation goes (the user's own choice kept).
    if !config.extra_args.iter().any(|a| a.starts_with("--preview-method")) {
        command.args(["--preview-method", "auto"]);
    }
    if let Some(device) = &config.cuda_device {
        command.env("CUDA_VISIBLE_DEVICES", device);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().map_err(|e| format!("{}: {e}", config.python))
}

/// Stops the ComfyUI Po started (and what it started), never another one.
fn stop_comfy(child: Option<std::process::Child>) {
    let Some(mut child) = child else { return };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill").args(["/F", "/T", "/PID", &child.id().to_string()]).creation_flags(0x0800_0000).output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

async fn submit_and_wait(config: &VideoConfig, spec: &Spec) -> Result<PathBuf, String> {
    let file = workflow_file(config, &spec.workflow);
    let workflow: Value = serde_json::from_str(&std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?).map_err(|e| e.to_string())?;
    // The image goes into ComfyUI's input folder, which `LoadImage` reads.
    let image = match &spec.image {
        Some(source) => {
            let name = format!("po_{}", Path::new(source).file_name().map_or("image.png".into(), |n| n.to_string_lossy().into_owned()));
            let input = Path::new(&config.comfy_dir).join("input");
            std::fs::create_dir_all(&input).map_err(|e| e.to_string())?;
            std::fs::copy(source, input.join(&name)).map_err(|e| format!("{source}: {e}"))?;
            Some(name)
        }
        None => None,
    };
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 % 1_000_000_000_000);
    let prefix = format!("po/{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    // What ComfyUI has, node by node: any workflow converts, whatever its nodes.
    if let Ok(response) = client().get(format!("{}/object_info", config.base())).timeout(std::time::Duration::from_secs(60)).send().await
        && let Ok(info) = response.json::<Value>().await
    {
        learn_widgets(&info);
        if let Some(classes) = info.as_object() {
            remember_nodes(config, classes.keys().cloned().collect());
        }
        if let Some(path) = known_nodes_path().map(|p| p.with_file_name("comfy-object-info.json")) {
            let _ = std::fs::write(path, info.to_string());
        }
    }
    let unknown = unknown_nodes(config, &workflow);
    if !unknown.is_empty() {
        return Err(unknown_said(&spec.workflow, &unknown));
    }
    let size = spec.width.zip(spec.height);
    let prompt = api_prompt_with(&workflow, &spec.prompt, spec.negative.as_deref(), image.as_deref(), &prefix, seed, size, spec.seconds, &spec.tuning)?;
    say(format!("4/6 generating ({})", spec.workflow));
    crate::studio_live::phase(4);
    queue(config, prompt).await
}

/// Gives ComfyUI a graph (API format) and waits for the video it writes; its websocket is
/// followed meanwhile (nodes, steps, previews) for the app.
pub(crate) async fn queue(config: &VideoConfig, prompt: Value) -> Result<PathBuf, String> {
    let sound = prompt.as_object().is_some_and(|m| m.values().any(|n| n.get("class_type").and_then(Value::as_str).is_some_and(|c| c.starts_with("MMAudio"))));
    crate::studio_live::graph(&prompt, sound);
    let client_id = format!("po-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
    // Connected before the graph goes: none of its messages is missed.
    let url = format!("{}/ws?clientId={client_id}", config.base().replacen("http", "ws", 1));
    let socket = tokio::time::timeout(std::time::Duration::from_secs(5), tokio_tungstenite::connect_async(url)).await.ok().and_then(Result::ok).map(|(s, _)| s);
    let follow = tokio::spawn(follow_comfy(socket));
    let outcome = wait_for(config, prompt, &client_id).await;
    follow.abort();
    crate::studio_live::pass_done(outcome.is_ok());
    outcome
}

/// ComfyUI's websocket: what it says of the graph running goes to the live state. Without it
/// (an older ComfyUI, a refused connection) the generation goes on all the same.
pub(crate) async fn follow_comfy(socket: Option<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>>) {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let Some(mut socket) = socket else { return };
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => {
                if let Ok(value) = serde_json::from_str::<Value>(text.as_str()) {
                    crate::studio_live::event(&value);
                }
            }
            Message::Binary(bytes) => crate::studio_live::preview(&bytes),
            Message::Close(_) => break,
            _ => {}
        }
    }
}

async fn wait_for(config: &VideoConfig, prompt: Value, client_id: &str) -> Result<PathBuf, String> {
    let answer: Value = client()
        .post(format!("{}/prompt", config.base()))
        .json(&json!({"prompt": prompt, "client_id": client_id}))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let id = answer.get("prompt_id").and_then(Value::as_str).ok_or_else(|| format!("ComfyUI refused the workflow: {}", refusal_said(&answer)))?.to_owned();
    let started = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(config.timeout_secs.unwrap_or(1800));
    loop {
        if started.elapsed() > limit {
            let _ = client().post(format!("{}/interrupt", config.base())).send().await;
            return Err(format!("no video after {} s: given up", limit.as_secs()));
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        crate::studio_live::tick();
        let Ok(response) = client().get(format!("{}/history/{id}", config.base())).send().await else { continue };
        let Ok(history) = response.json::<Value>().await else { continue };
        let Some(entry) = history.get(&id) else { continue };
        let status = entry.pointer("/status/status_str").and_then(Value::as_str).unwrap_or("");
        if status == "error" {
            return Err(format!("ComfyUI: {}", error_said(entry.pointer("/status/messages").unwrap_or(&Value::Null))));
        }
        let outputs = entry.get("outputs").and_then(Value::as_object);
        for files in outputs.into_iter().flat_map(|o| o.values()) {
            for key in ["videos", "gifs", "images", "audio"] {
                for file in files.get(key).and_then(Value::as_array).into_iter().flatten() {
                    let name = file.get("filename").and_then(Value::as_str).unwrap_or("");
                    let lower = name.to_lowercase();
                    if [".mp4", ".webm", ".mov", ".gif", ".webp", ".png", ".jpg", ".jpeg", ".flac", ".mp3", ".wav"].iter().any(|x| lower.ends_with(x)) {
                        let sub = file.get("subfolder").and_then(Value::as_str).unwrap_or("");
                        return Ok(Path::new(&config.output_dir).join(sub).join(name));
                    }
                }
            }
        }
        if entry.pointer("/status/completed").and_then(Value::as_bool) == Some(true) {
            return Err("ComfyUI finished without a video in its outputs".into());
        }
    }
}

/// The one workflow Po comes with: ComfyUI's own Wan 2.2 5B template (MIT), a video from a text
/// or from an image, small enough for a 8 GB card. Its models carry their addresses: the Studio
/// downloads them, checked. Nothing else is offered by default.
pub const BASE_WORKFLOW: (&str, &str) = ("Video_Wan22_5B", include_str!("workflows/Video_Wan22_5B.json"));

/// Po's own workflows folder.
pub fn own_workflows_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("po").join("workflows")
}

/// Puts the base workflow in a folder that has no workflow yet; its name when it did.
pub fn seed_base(dir: &Path) -> Option<String> {
    let has_one = std::fs::read_dir(dir).ok()?.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")));
    if has_one {
        return None;
    }
    std::fs::write(dir.join(format!("{}.json", BASE_WORKFLOW.0)), BASE_WORKFLOW.1).ok()?;
    Some(BASE_WORKFLOW.0.to_owned())
}

/// `po studio setup [workflows folder]`: finds ComfyUI on this PC and writes the setup.
pub fn setup(workflows: Option<&str>) -> Result<String, String> {
    let home = dirs::home_dir().ok_or("no home folder")?;
    let mut found = None;
    let mut candidates: Vec<PathBuf> = Vec::new();
    for base in [home.join("ComfyUI-Installs"), home.join("ComfyUI"), PathBuf::from("C:\\ComfyUI")] {
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for entry in entries.flatten().map(|e| e.path()).chain(std::iter::once(base.clone())) {
            for dir in [entry.join("ComfyUI"), entry.clone()] {
                if dir.join("main.py").is_file() && !candidates.contains(&dir) {
                    candidates.push(dir.clone());
                    found.get_or_insert(dir);
                }
            }
        }
    }
    let _ = found;
    let python_of = |dir: &Path| [dir.join(".venv").join("Scripts").join("python.exe"), dir.join("venv").join("Scripts").join("python.exe")].into_iter().find(|p| p.is_file());
    // The install that has its Python (a bare copy of ComfyUI cannot run).
    let (comfy, python) = candidates
        .iter()
        .find_map(|dir| python_of(dir).map(|p| (dir.clone(), p)))
        .ok_or("no ComfyUI with its Python was found (set comfy_dir and python in video.toml)")?;
    let mut extra_args = vec!["--reserve-vram".to_owned(), "1.5".to_owned()];
    if let Some(shared) = dirs::config_dir().map(|d| d.join("Comfy Desktop").join("shared_model_paths.yaml")).filter(|p| p.is_file()) {
        extra_args.push("--extra-model-paths-config".into());
        extra_args.push(shared.display().to_string());
    }
    let workflows_dir = workflows.map(PathBuf::from).unwrap_or_else(own_workflows_dir);
    std::fs::create_dir_all(&workflows_dir).map_err(|e| e.to_string())?;
    let base = (workflows.is_none()).then(|| seed_base(&workflows_dir)).flatten();
    let config = VideoConfig {
        comfy_dir: comfy.display().to_string(),
        python: python.display().to_string(),
        output_dir: home.join("Videos").join("comfyui").display().to_string(),
        workflows_dir: workflows_dir.display().to_string(),
        default_workflow: base,
        extra_args,
        ..VideoConfig::default()
    };
    let path = config_path().ok_or("no data folder")?;
    std::fs::write(&path, toml::to_string_pretty(&config).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

/// `po studio …`: `setup [workflows folder]`, `list`, `run <spec>`.
pub async fn command(argument: Option<&str>) -> Result<(), String> {
    let argument = argument.unwrap_or("").trim();
    let (verb, rest) = argument.split_once(' ').map_or((argument, ""), |(v, r)| (v, r.trim()));
    match verb {
        "setup" => {
            let path = setup((!rest.is_empty()).then_some(rest))?;
            println!("{}", po_i18n::t!("video.setup_written", path = path));
            Ok(())
        }
        "run" => run(rest).await,
        // The models a workflow lacks: where Po finds them; `fetch` downloads them; a file and
        // an address download that one from there.
        // A sound added to a video already made (MMAudio), here and now.
        "sound" => {
            let (path, heard) = rest.split_once(' ').map_or((rest, ""), |(p, h)| (p, h.trim()));
            if path.is_empty() {
                return Err("po studio sound <video> [what is heard]".into());
            }
            let config = load_config().ok_or("no Studio set up (po studio setup)")?;
            crate::sound::models(&config)?;
            let about: Value = std::fs::read_to_string(crate::studio::sidecar(Path::new(path))).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let spec = Spec {
                prompt: about.get("prompt").and_then(Value::as_str).unwrap_or_default().to_owned(),
                sound: Some(heard.to_owned()),
                sound_only: Some(path.to_owned()),
                ..Default::default()
            };
            let dir = dirs::config_dir().ok_or("no data folder")?.join("po").join("video");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let spec_path = dir.join(format!("{}-sound.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
            std::fs::write(&spec_path, serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            run(&spec_path.display().to_string()).await
        }
        // (`models` shows; `fetch` downloads.)
        "models" | "fetch" => {
            let config = load_config().ok_or("no Studio set up (po studio setup)")?;
            let fetch = verb == "fetch";
            let words: Vec<&str> = rest.split_whitespace().collect();
            let Some(workflow) = words.first().map(|w| (*w).to_owned()).or_else(|| config.default_workflow.clone()) else {
                return Err("which workflow?".into());
            };
            let given = (words.len() >= 3).then(|| (words[1].to_owned(), words[2].to_owned()));
            if given.is_none() {
                let list = crate::studio_models::missing(&config, &workflow).await?;
                if list.is_empty() {
                    println!("{}", po_i18n::t!("video.models_none", workflow = workflow));
                    return Ok(());
                }
                for s in &list {
                    match &s.repo {
                        Some(repo) => println!("  {}  {} Mo  <- {repo}  -> {}", s.file, s.bytes >> 20, s.folder),
                        None => println!("  {}  {}", s.file, s.error.clone().unwrap_or_default()),
                    }
                }
                if !fetch {
                    println!("{}", po_i18n::t!("video.models_how"));
                    return Ok(());
                }
            }
            crate::studio_models::start_fetch(workflow, given)?;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                let Some(t) = crate::studio_models::task() else { break };
                print!("\r  {} {} / {} Mo   ", t.folder, t.done_bytes >> 20, t.total_bytes >> 20);
                let _ = std::io::Write::flush(&mut std::io::stdout());
                match t.stage.as_str() {
                    "done" => {
                        println!("
{}", t.error.unwrap_or_else(|| po_i18n::t!("video.models_done").to_owned()));
                        break;
                    }
                    "failed" => return Err(t.error.unwrap_or_default()),
                    _ => {}
                }
            }
            Ok(())
        }
        // ComfyUI installed by Po in its own folder (the latest stable portable build, checked).
        "install" => {
            let variant = po_local::install::comfy_variant(po_local::install::nvidia_driver());
            let plan = po_local::install::plan_comfy((!rest.is_empty()).then_some(rest), variant).await?;
            println!("{}", po_i18n::t!("video.installing", folder = format!("{} {}", plan.release, plan.backend), size = plan.bytes() >> 20));
            let last = std::sync::Mutex::new(None::<po_local::install::Stage>);
            let installed = po_local::install::install_comfy(&plan, &|stage, done, total| {
                let mut seen = last.lock().unwrap_or_else(|e| e.into_inner());
                if stage == po_local::install::Stage::Downloading {
                    print!("\r  {} / {} Mo   ", done >> 20, total >> 20);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                } else if *seen != Some(stage) {
                    println!("
  {stage:?}");
                }
                *seen = Some(stage);
            })
            .await?;
            println!("{}", po_i18n::t!("video.installed", path = installed.path.display()));
            Ok(())
        }
        // The Studio uses the ComfyUI Po installed (the models and workflows stay where they are).
        "use-po" => {
            let (comfy, python) = po_local::install::active_comfy().ok_or("no ComfyUI installed by Po (po studio install)")?;
            let mut config = load_config().unwrap_or_default();
            if config.output_dir.is_empty() || config.workflows_dir.is_empty() {
                setup(None)?;
                config = load_config().unwrap_or_default();
            }
            use_comfy(Some((comfy.clone(), python)))?;
            let _ = config;
            println!("{}", po_i18n::t!("video.using_po", path = comfy.display()));
            Ok(())
        }
        _ => {
            let studio = crate::studio::info().await;
            if !studio.set_up {
                println!("{}", po_i18n::t!("video.no_setup"));
                return Ok(());
            }
            let state = if studio.comfy_running { "ComfyUI ●" } else if studio.comfy_ready { "ComfyUI ○" } else { "ComfyUI ✗" };
            println!("{state}  {}", studio.comfy_dir);
            println!("
Workflows :");
            for w in &studio.workflows {
                let mark = if w.default { "★" } else { " " };
                println!("  {mark} {} [{}]{}", w.name, w.kind, if w.needs_image { po_i18n::t!("video.needs_image") } else { "" });
                for missing in &w.missing {
                    println!("      {}", po_i18n::t!("studio.missing", file = missing));
                }
            }
            println!("
{}", po_i18n::t!("studio.models"));
            for g in &studio.models {
                println!("  {:<22} {:>3} · {:.1} Go", g.kind, g.files.len(), g.bytes as f64 / 1e9);
            }
            println!("
{}", po_i18n::t!("studio.gallery", n = studio.gallery.len()));
            for item in studio.gallery.iter().take(5) {
                println!("  {}  {}", item.name, item.prompt.as_deref().unwrap_or("").chars().take(70).collect::<String>());
            }
            Ok(())
        }
    }
}

// ---- The tool the model calls ----

pub struct GenerateTool;

#[async_trait::async_trait]
impl po_tools::Tool for GenerateTool {
    fn name(&self) -> &str {
        "generate"
    }

    fn spec(&self) -> po_core::ToolSpec {
        let list = load_config().map(|c| workflows(&c)).unwrap_or_default();
        let optional = |n: &str| {
            load_config()
                .and_then(|c| std::fs::read_to_string(Path::new(&c.workflows_dir).join(format!("{n}.json"))).ok())
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some_and(|w| takes_image(&w))
        };
        let names: Vec<String> = list
            .iter()
            .map(|(n, image)| match (*image, optional(n)) {
                (true, _) => format!("{n} (from an image)"),
                (false, true) => format!("{n} (from a text, or an image if given)"),
                _ => n.clone(),
            })
            .collect();
        po_core::ToolSpec::new(
            "generate",
            format!(
                "Generates a video (with its sound if asked) or an image, by the workflow chosen, on this PC with ComfyUI, from a text or an image. The user confirms each generation. It runs once your turn is over, \
                 as a job of its own: the local engine (you) pauses during it, so say what you have to say, then end your \
                 turn (`done`) without another call; you are told when the video is ready, with its path - read it to show it. \
                 A workflow \"from an image\" needs `image`: the one the user attached, else ask them for one first. Workflows: {}.",
                if names.is_empty() { "none set up (po studio setup)".to_owned() } else { names.join(", ") }
            ),
            json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string", "description": "What the video shows, in English, concrete (subject, motion, camera, light)"},
                    "negative": {"type": "string", "description": "What to avoid (optional)"},
                    "image": {"type": "string", "description": "The image to start from (a path), for a workflow from an image"},
                    "workflow": {"type": "string", "description": "Which workflow (the default one otherwise)"},
                    "seconds": {"type": "number", "description": "Length in seconds (the workflow's own otherwise, often 5)"},
                    "width": {"type": "integer", "description": "Width in pixels, with height (the workflow's own otherwise)"},
                    "height": {"type": "integer"},
                    "sound": {"type": "string", "description": "Add a sound after the video (MMAudio): what is heard, concrete, in English (sounds, not images); empty for the prompt itself. Omit for a silent video"},
                    "steps": {"type": "integer", "description": "Sampling steps (the workflow's own otherwise)"},
                    "cfg": {"type": "number", "description": "Guidance (the workflow's own otherwise)"},
                    "seed": {"type": "integer", "description": "A fixed seed, to make the same again"}
                },
                "required": ["prompt"]
            }),
        )
    }

    fn permission(&self, _input: &Value) -> po_core::tool::Permission {
        // A generation takes the card for minutes and pauses the engine: always the user's call.
        po_core::tool::Permission::Ask
    }

    async fn run(&self, id: &str, input: Value, ctx: &po_tools::ToolContext) -> po_core::ToolOutcome {
        use po_core::ToolOutcome;
        let Some(config) = load_config() else {
            return ToolOutcome::error(id, "no video setup on this PC: the user runs `po studio setup` first");
        };
        let Some(prompt) = input.get("prompt").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) else {
            return ToolOutcome::error(id, "`prompt` is missing: what should the video show?");
        };
        let list = workflows(&config);
        let wanted = input.get("workflow").and_then(Value::as_str).map(|w| w.replace('\\', "/")).or_else(|| config.default_workflow.clone()).or_else(|| list.first().map(|w| w.0.clone()));
        // A draft is tried by its exact name (`drafts/<name>`).
        let draft = wanted.as_ref().and_then(|w| drafts(&config).into_iter().find(|(n, _)| n.eq_ignore_ascii_case(w)));
        let Some((workflow, from_image)) = draft.or_else(|| wanted.as_ref().and_then(|w| list.iter().find(|(n, _)| n == w || n.to_lowercase().contains(&w.to_lowercase())).cloned())) else {
            return ToolOutcome::error(id, format!("no such workflow: {} - there are: {}", wanted.unwrap_or_default(), list.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(", ")));
        };
        let image = match input.get("image").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) {
            Some(path) => match ctx.workspace.resolve_for_read(path) {
                Ok(resolved) if resolved.is_file() => Some(resolved.display().to_string()),
                _ => return ToolOutcome::error(id, format!("{path}: no such image")),
            },
            None => None,
        };
        if from_image && image.is_none() {
            return ToolOutcome::error(id, format!("{workflow} starts from an image: ask the user for one (they can attach it), then call again with `image`"));
        }
        // A node ComfyUI does not have: said now, not after pausing the engine for minutes.
        let unknown = std::fs::read_to_string(workflow_file(&config, &workflow)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|w| unknown_nodes(&config, &w)).unwrap_or_default();
        if !unknown.is_empty() {
            return ToolOutcome::error(id, unknown_said(&workflow, &unknown));
        }
        let number = |k: &str| input.get(k).and_then(Value::as_f64);
        let spec = Spec {
            prompt: prompt.to_owned(),
            negative: input.get("negative").and_then(Value::as_str).map(str::to_owned),
            image,
            workflow: workflow.clone(),
            width: number("width").map(|v| v as u32),
            height: number("height").map(|v| v as u32),
            seconds: number("seconds").map(|v| v as f32),
            sound: input.get("sound").and_then(Value::as_str).map(str::to_owned),
            sound_only: None,
            tuning: Tuning {
                steps: number("steps").map(|v| v as u32),
                cfg: number("cfg").map(|v| v as f32),
                seed: number("seed").map(|v| v as u64),
                ..Tuning::default()
            },
        };
        let Some(dir) = dirs::config_dir().map(|d| d.join("po").join("video")) else { return ToolOutcome::error(id, "no data folder") };
        let _ = std::fs::create_dir_all(&dir);
        let spec_path = dir.join(format!("{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        if let Err(e) = std::fs::write(&spec_path, serde_json::to_string_pretty(&spec).unwrap_or_default()) {
            return ToolOutcome::error(id, e.to_string());
        }
        let po = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "po".into());
        let command = format!("\"{po}\" studio run \"{}\"", spec_path.display());
        let label = format!("studio: {}", prompt.chars().take(50).collect::<String>());
        if !po_tools::jobs::defer(&command, ctx.workspace.root(), &label) {
            return ToolOutcome::ok(id, "This generation is already kept: it starts when your turn is over. End your turn now (`done`).");
        }
        ToolOutcome::ok(
            id,
            format!(
                "Kept: the generation ({workflow}) starts as soon as your turn is over, in the background; the local engine pauses \
                 meanwhile. Say now what you have to say, then end your turn (`done`) without another call. You are told when \
                 it is over: the job's last line is `RESULT: <path>` (a video or an image) - read that path to show it."
            ),
        )
        .with_display(po_i18n::t!("video.kept", workflow = workflow))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failed run says the node and its exception, not the inputs it had (a tensor printed).
    #[test]
    fn a_comfyui_error_says_the_node_and_its_message_only() {
        let messages = json!([
            ["execution_start", {"prompt_id": "a"}],
            ["execution_error", {"node_id": "12", "node_type": "TextEncodeQwenImage21", "exception_type": "TypeError",
                "exception_message": "execute() got an unexpected keyword argument 'image_1'. Did you mean 'images'?\n",
                "current_inputs": {"image_1": ["tensor([[[[0.2431, 0.2353]]]])".repeat(200)]}, "traceback": ["..."]}]
        ]);
        assert_eq!(
            error_said(&messages),
            "TextEncodeQwenImage21 (node 12): execute() got an unexpected keyword argument 'image_1'. Did you mean 'images'? (TypeError)"
        );
        let refused = json!({"error": {"type": "prompt_outputs_failed_validation", "message": "Prompt outputs failed validation", "details": ""},
            "node_errors": {"7": {"class_type": "CLIPLoader", "errors": [{"message": "Value not in list", "details": "type: 'x' not in ['qwen_image']"}]}}});
        assert_eq!(refusal_said(&refused), "Prompt outputs failed validation; CLIPLoader (node 7): Value not in list: type: 'x' not in ['qwen_image']");
    }

    /// A workflow as ComfyUI's interface saves it: the prompt, the image, the prefix and the seed
    /// go where they belong, the negative text stays, and every value keeps its name.
    #[test]
    fn an_interface_workflow_becomes_an_api_prompt_with_the_users_text_and_image() {
        let workflow = json!({
            "nodes": [
                {"id": 1, "type": "LoadImage", "widgets_values": ["old.png", "image"], "inputs": []},
                {"id": 6, "type": "CLIPTextEncode", "widgets_values": ["old positive"], "inputs": [{"name": "clip", "link": 1}]},
                {"id": 7, "type": "CLIPTextEncode", "widgets_values": ["blurry"], "inputs": [{"name": "clip", "link": 2}]},
                {"id": 4, "type": "CLIPLoader", "widgets_values": ["umt5.safetensors", "wan"], "inputs": []},
                {"id": 8, "type": "WanImageToVideo", "widgets_values": [640, 640, 81, 1], "inputs": [{"name": "positive", "link": 3}, {"name": "negative", "link": 4}, {"name": "start_image", "link": 6}]},
                {"id": 9, "type": "KSamplerAdvanced", "widgets_values": ["enable", 42, "randomize", 4, 1, "euler", "simple", 0, 2, "enable"], "inputs": []},
                {"id": 13, "type": "SaveVideo", "widgets_values": ["video/old", "auto", "auto"], "inputs": []},
                {"id": 20, "type": "Note", "widgets_values": ["just a note"]}
            ],
            "links": [[1, 4, 0, 6, 0, "CLIP"], [2, 4, 0, 7, 0, "CLIP"], [3, 6, 0, 8, 0, "CONDITIONING"], [4, 7, 0, 8, 1, "CONDITIONING"], [6, 1, 0, 8, 2, "IMAGE"]]
        });
        assert!(needs_image(&workflow));
        let api = api_prompt(&workflow, "a cat walking", None, Some("po_cat.png"), "po/x", 7).unwrap();
        assert_eq!(api["6"]["inputs"]["text"], "a cat walking");
        assert_eq!(api["7"]["inputs"]["text"], "blurry");
        assert_eq!(api["1"]["inputs"]["image"], "po_cat.png");
        assert_eq!(api["13"]["inputs"]["filename_prefix"], "po/x");
        assert_eq!(api["9"]["inputs"]["noise_seed"], 7);
        assert_eq!(api["9"]["inputs"]["steps"], 4, "control_after_generate is skipped, the values keep their names");
        assert_eq!(api["8"]["inputs"]["positive"], json!(["6", 0]));
        assert!(api.get("20").is_none(), "notes are not nodes");
        assert!(api_prompt(&workflow, "x", None, None, "p", 1).unwrap_err().contains("image"));
        assert_eq!(settings(&workflow).width, Some(640));
        assert_eq!(settings(&workflow).frames, Some(81));
        let longer = api_prompt_with(&workflow, "x", None, Some("i.png"), "p", 1, Some((725, 480)), Some(3.0), &Tuning::default()).unwrap();
        assert_eq!(longer["8"]["inputs"]["width"], 720, "a multiple of 16");
        assert_eq!(longer["8"]["inputs"]["length"], 49, "3 s at 16 fps, as 4k+1");
        assert_eq!(frames_for(5.0, 16.0), 81);
    }
}

#[cfg(test)]
mod learned {
    use super::*;

    /// A node ComfyUI does not have is found before a generation, with the names that come close;
    /// the nodes Po adds itself are not counted, and nothing is said with no list to compare.
    #[test]
    fn an_unknown_node_is_said_with_the_close_ones() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("nodes.json");
        // SAFETY: only this test reads PO_COMFY_NODES.
        unsafe { std::env::set_var("PO_COMFY_NODES", &list) };
        let config = VideoConfig { comfy_dir: "C:/comfy".into(), ..Default::default() };
        let workflow = json!({"nodes": [
            {"id": 1, "type": "CLIPTextEncodeQwenImageEditPlus", "widgets_values": []},
            {"id": 2, "type": "KSampler", "widgets_values": []},
            {"id": 3, "type": "UnetLoaderGGUF", "widgets_values": []},
            {"id": 4, "type": "Note", "widgets_values": []}
        ]});
        assert!(unknown_nodes(&config, &workflow).is_empty());
        remember_nodes(&config, vec!["KSampler".into(), "TextEncodeQwenImageEditPlus".into(), "TextEncodeQwenImageEdit".into(), "CLIPTextEncode".into(), "VAEDecode".into()]);
        let missing = unknown_nodes(&config, &workflow);
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_eq!(missing[0].0, "CLIPTextEncodeQwenImageEditPlus");
        assert_eq!(missing[0].1.first().map(String::as_str), Some("TextEncodeQwenImageEditPlus"));
        let other = VideoConfig { comfy_dir: "D:/other".into(), ..Default::default() };
        assert!(unknown_nodes(&other, &workflow).is_empty(), "another ComfyUI's list says nothing");
    }

    /// With the `/object_info` of a real ComfyUI (`PO_TEST_OBJECT_INFO`), the widgets Po learns for
    /// the common nodes begin with the ones it knows by heart, the seed's extra slot included.
    #[test]
    #[ignore]
    fn the_widgets_comfyui_gives_match_the_known_ones() {
        let Ok(path) = std::env::var("PO_TEST_OBJECT_INFO") else { return };
        let info: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        super::learn_widgets(&info);
        for kind in ["KSamplerAdvanced", "CLIPTextEncode", "WanImageToVideo", "LoadImage", "VAELoader", "CreateVideo", "SaveVideo", "LoraLoaderModelOnly"] {
            let learned = super::widget_names(kind).unwrap();
            let known: Vec<String> = super::known_widgets(kind).unwrap().iter().map(|s| (*s).to_owned()).collect();
            // A newer ComfyUI may add widgets after the known ones: older workflows stay valid.
            assert_eq!(&learned[..known.len()], &known[..], "{kind}");
        }
    }
}

#[cfg(test)]
mod base_workflow {
    use super::*;

    /// The base workflow: from a text, its bypassed image loader stays out; from an image, it
    /// runs and feeds the latent; size and length come from the latent node.
    #[test]
    fn the_base_workflow_runs_from_a_text_or_an_image() {
        let workflow: Value = serde_json::from_str(BASE_WORKFLOW.1).unwrap();
        assert!(!needs_image(&workflow), "a text is enough");
        assert!(takes_image(&workflow));
        let text = api_prompt(&workflow, "a red fox in the snow", None, None, "po/x", 5).unwrap();
        assert!(!text.as_object().unwrap().values().any(|n| n["class_type"] == "LoadImage"));
        let latent = text.as_object().unwrap().values().find(|n| n["class_type"] == "Wan22ImageToVideoLatent").unwrap();
        assert!(latent["inputs"].get("start_image").is_none());
        let image = api_prompt(&workflow, "a red fox", None, Some("po_fox.png"), "po/x", 5).unwrap();
        let loader = image.as_object().unwrap().iter().find(|(_, n)| n["class_type"] == "LoadImage").map(|(id, _)| id.clone()).unwrap();
        let latent = image.as_object().unwrap().values().find(|n| n["class_type"] == "Wan22ImageToVideoLatent").unwrap();
        assert_eq!(latent["inputs"]["start_image"][0], loader);
        assert_eq!(settings(&workflow).width, Some(1280));
        let sized = api_prompt_with(&workflow, "x", None, None, "p", 1, Some((640, 352)), Some(3.0), &Tuning::default()).unwrap();
        let latent = sized.as_object().unwrap().values().find(|n| n["class_type"] == "Wan22ImageToVideoLatent").unwrap();
        assert_eq!(latent["inputs"]["width"], 640);
        let models = crate::studio_models::needed(&workflow);
        assert_eq!(models.len(), 3);
        assert!(models.iter().all(|m| m.url.as_deref().is_some_and(|u| u.starts_with("https://huggingface.co/Comfy-Org/"))));
    }

    /// A bypassed node passes on what it receives (its input of the same type); a muted one,
    /// nothing.
    #[test]
    fn a_bypassed_node_passes_through() {
        let workflow = json!({
            "nodes": [
                {"id": 1, "type": "UNETLoader", "mode": 0, "widgets_values": ["m.safetensors", "default"], "outputs": [{"type": "MODEL", "links": [10]}]},
                {"id": 2, "type": "LoraLoaderModelOnly", "mode": 4, "inputs": [{"name": "model", "type": "MODEL", "link": 10}], "widgets_values": ["l.safetensors", 1.0]},
                {"id": 3, "type": "KSampler", "mode": 0, "inputs": [{"name": "model", "type": "MODEL", "link": 11}, {"name": "positive", "type": "CONDITIONING", "link": 12}], "widgets_values": [1, "fixed", 4, 1.0, "euler", "simple", 1.0]},
                {"id": 4, "type": "CLIPTextEncode", "mode": 0, "widgets_values": ["x"]},
                {"id": 5, "type": "CLIPTextEncode", "mode": 2, "widgets_values": ["muted"]}
            ],
            "links": [[10, 1, 0, 2, 0, "MODEL"], [11, 2, 0, 3, 0, "MODEL"], [12, 4, 0, 3, 1, "CONDITIONING"]]
        });
        let api = api_prompt(&workflow, "p", None, None, "x", 1).unwrap();
        assert_eq!(api["3"]["inputs"]["model"], json!(["1", 0]), "through the bypassed LoRA");
        assert!(api.get("2").is_none() && api.get("5").is_none());
    }
}

#[cfg(test)]
mod tuning {
    use super::*;

    /// Steps change a two-pass sampling keeping each pass's share; guidance, frame rate and a
    /// model replaced go where the workflow names them.
    #[test]
    fn the_tuning_goes_in() {
        let mut api = serde_json::Map::new();
        api.insert("1".into(), json!({"class_type": "KSamplerAdvanced", "inputs": {"steps": 4, "cfg": 1.0, "start_at_step": 0, "end_at_step": 2}}));
        api.insert("2".into(), json!({"class_type": "KSamplerAdvanced", "inputs": {"steps": 4, "cfg": 1.0, "start_at_step": 2, "end_at_step": 10000}}));
        api.insert("3".into(), json!({"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": "sub/high.gguf"}}));
        api.insert("4".into(), json!({"class_type": "CreateVideo", "inputs": {"fps": 16.0}}));
        let tuning = Tuning { steps: Some(8), cfg: Some(3.5), fps: Some(24.0), models: vec![("high.gguf".into(), "other.gguf".into())], ..Tuning::default() };
        tune(&mut api, &tuning);
        assert_eq!((api["1"]["inputs"]["steps"].clone(), api["1"]["inputs"]["end_at_step"].clone()), (json!(8), json!(4)));
        assert_eq!((api["2"]["inputs"]["start_at_step"].clone(), api["2"]["inputs"]["end_at_step"].clone()), (json!(4), json!(10000)));
        assert_eq!(api["1"]["inputs"]["cfg"], json!(3.5));
        assert_eq!(api["3"]["inputs"]["unet_name"], json!("other.gguf"));
        assert_eq!(api["4"]["inputs"]["fps"], json!(24.0));
    }
}
