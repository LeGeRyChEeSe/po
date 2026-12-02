//! The sound of a video: a second pass with MMAudio, after the video (most video models, Wan
//! among them, make images only) or on a video of the gallery. MMAudio reads the frames at 25 per
//! second - a rule fixed in its code - so the video is read again at that rate, and the length
//! asked of it is that of the frames truly read: asked for more, it cuts its own sound short.
//! The video is then put together again at 25 frames per second with its sound.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::video::{Spec, VideoConfig};

/// The only rate MMAudio reads frames at.
pub const FPS: f64 = 25.0;

/// What is avoided when nothing else is said: a sound for the scene, not a soundtrack.
const NEGATIVE: &str = "music, song, melody, speech, words, voiceover, narration, silence, abrupt cut, echo";

/// The frames VideoHelperSuite gives when it reads `frames` at `source` per second again at
/// `target` (measured: 47 at 16 → 72, 31 at 16 → 47, 121 at 16 → 188).
pub fn frames_read(frames: u32, source: f64, target: f64) -> u32 {
    if frames == 0 || source <= 0.0 || target <= 0.0 {
        return 0;
    }
    ((frames as f64 - 1.0) * target / source.max(1.0)) as u32 + 1
}

/// A video's frames and rate, as ffprobe counts them.
fn measure(path: &Path) -> Result<(u32, f64), String> {
    let out = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-count_packets", "-show_entries", "stream=nb_read_packets,avg_frame_rate", "-of", "default=noprint_wrappers=1"])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe: {e} (ffmpeg is needed to add a sound)"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut frames = None;
    let mut rate = 0.0;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("nb_read_packets=") {
            frames = v.trim().parse().ok();
        } else if let Some((a, b)) = line.strip_prefix("avg_frame_rate=").and_then(|v| v.trim().split_once('/')) {
            let (a, b): (f64, f64) = (a.parse().unwrap_or(0.0), b.parse().unwrap_or(0.0));
            if b > 0.0 {
                rate = a / b;
            }
        }
    }
    match frames {
        Some(f) if rate > 0.0 => Ok((f, rate)),
        _ => Err(format!("{}: not a video ffprobe can read", path.display())),
    }
}

/// MMAudio's files: its model, and the VAE, Synchformer and CLIP it needs beside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Models {
    pub model: String,
    pub vae: String,
    pub synchformer: String,
    pub clip: String,
}

/// The model files in the folders ComfyUI reads for MMAudio; the model the setup names first,
/// else a large 44 kHz one.
pub fn models(config: &VideoConfig) -> Result<Models, String> {
    let files: Vec<String> = crate::studio::models(config).into_iter().filter(|g| g.kind == "mmaudio").flat_map(|g| g.files).collect();
    let pick = |test: &dyn Fn(&str) -> bool| files.iter().find(|f| test(&f.to_lowercase())).cloned();
    let model = config
        .audio_model
        .clone()
        .filter(|m| files.contains(m))
        .or_else(|| pick(&|f| f.starts_with("mmaudio_large_44k")))
        .or_else(|| pick(&|f| f.starts_with("mmaudio_") && !f.contains("vae") && !f.contains("synchformer")));
    let vae = pick(&|f| f.starts_with("mmaudio_vae_44k"));
    let synchformer = pick(&|f| f.contains("synchformer"));
    let clip = pick(&|f| f.contains("dfn5b-clip"));
    match (model, vae, synchformer, clip) {
        (Some(model), Some(vae), Some(synchformer), Some(clip)) => Ok(Models { model, vae, synchformer, clip }),
        (model, vae, synchformer, clip) => {
            let mut lacking = Vec::new();
            for (name, found) in [("a model (mmaudio_large_44k_v2)", model), ("mmaudio_vae_44k", vae), ("mmaudio_synchformer", synchformer), ("apple_DFN5B-CLIP-ViT-H-14-384", clip)] {
                if found.is_none() {
                    lacking.push(name);
                }
            }
            Err(format!("MMAudio's files are missing in ComfyUI's mmaudio folder: {} (Kijai/MMAudio_safetensors on Hugging Face)", lacking.join(", ")))
        }
    }
}

/// The guidance: the setup's, else 3 for a fine-tuned model (4.5 drowns it in a generic noise),
/// 4.5 for MMAudio's own.
fn guidance(config: &VideoConfig, model: &str) -> f64 {
    config.audio_cfg.map(f64::from).unwrap_or(if model.contains("v2") || model.ends_with("44k.safetensors") { 4.5 } else { 3.0 })
}

/// The graph, in ComfyUI's API format: the video read at 25 frames per second, MMAudio, and the
/// video put together again with its sound.
#[allow(clippy::too_many_arguments)]
pub fn graph(models: &Models, video: &str, seconds: f64, prompt: &str, negative: &str, seed: u64, prefix: &str, cfg: f64) -> Value {
    let load = json!({
        "class_type": "VHS_LoadVideoPath",
        "inputs": {"video": video, "force_rate": FPS, "custom_width": 0, "custom_height": 0, "frame_load_cap": 0, "skip_first_frames": 0, "select_every_nth": 1}
    });
    json!({
        "1": load,
        "2": {"class_type": "MMAudioModelLoader", "inputs": {"mmaudio_model": models.model, "base_precision": "fp16"}},
        "3": {"class_type": "MMAudioFeatureUtilsLoader", "inputs": {"vae_model": models.vae, "synchformer_model": models.synchformer, "clip_model": models.clip, "mode": "44k", "precision": "fp16"}},
        "4": {"class_type": "MMAudioSampler", "inputs": {
            "mmaudio_model": ["2", 0], "feature_utils": ["3", 0], "images": ["1", 0],
            "duration": (seconds * 100.0).floor() / 100.0, "steps": 25, "cfg": cfg, "seed": seed,
            "prompt": prompt, "negative_prompt": negative, "mask_away_clip": false, "force_offload": true
        }},
        "5": {"class_type": "CreateVideo", "inputs": {"images": ["1", 0], "fps": FPS, "audio": ["4", 0]}},
        "6": {"class_type": "SaveVideo", "inputs": {"video": ["5", 0], "filename_prefix": prefix, "format": "auto", "codec": "auto"}}
    })
}

/// Each node's required inputs the graph leaves out, given the default ComfyUI declares (or a
/// choice's first): nodes gain inputs from one version to the next.
pub fn fill_defaults(api: &mut Value, info: &Value) {
    let Some(nodes) = api.as_object_mut() else { return };
    for node in nodes.values_mut() {
        let class = node.get("class_type").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(required) = info.pointer(&format!("/{class}/input/required")).and_then(Value::as_object) else { continue };
        let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else { continue };
        for (name, spec) in required {
            if inputs.contains_key(name) {
                continue;
            }
            let default = spec.get(1).and_then(|o| o.get("default")).cloned().or_else(|| spec.get(0).and_then(Value::as_array).and_then(|choices| choices.first().cloned()));
            if let Some(value) = default {
                inputs.insert(name.clone(), value);
            }
        }
    }
}

/// A name without the counter ComfyUI adds (`20261202-160431_00001_` → `20261202-160431`).
fn without_counter(stem: &str) -> &str {
    let trimmed = stem.strip_suffix('_').unwrap_or(stem);
    match trimmed.rsplit_once('_') {
        Some((head, count)) if count.len() == 5 && count.chars().all(|c| c.is_ascii_digit()) => head,
        _ => stem,
    }
}

/// Adds a sound to `video` (ComfyUI running): the new file, beside it.
pub async fn add(config: &VideoConfig, video: &Path, spec: &Spec) -> Result<PathBuf, String> {
    let models = models(config)?;
    let (frames, rate) = measure(video)?;
    let seconds = frames_read(frames, rate, FPS) as f64 / FPS;
    let prompt = spec.sound.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&spec.prompt);
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 % 1_000_000_000);
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let prefix = format!("po/{}-sound", without_counter(&stem));
    let mut api = graph(&models, &video.display().to_string(), seconds, prompt, NEGATIVE, seed, &prefix, guidance(config, &models.model));
    let mut info = serde_json::Map::new();
    for class in ["VHS_LoadVideoPath", "MMAudioSampler", "MMAudioModelLoader", "MMAudioFeatureUtilsLoader", "CreateVideo", "SaveVideo"] {
        if let Ok(response) = crate::video::client().get(format!("{}/object_info/{class}", config.base())).send().await
            && let Ok(Value::Object(one)) = response.json::<Value>().await
        {
            info.extend(one);
        }
    }
    fill_defaults(&mut api, &Value::Object(info));
    crate::video::say(format!("   sound: {seconds:.2} s with {} ({prompt})", models.model));
    crate::video::queue(config, api).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frames VideoHelperSuite truly gives, and so the length asked of MMAudio.
    #[test]
    fn the_length_asked_is_that_of_the_frames_read() {
        assert_eq!(frames_read(47, 16.0, FPS), 72);
        assert_eq!(frames_read(31, 16.0, FPS), 47);
        assert_eq!(frames_read(121, 16.0, FPS), 188);
        assert_eq!(frames_read(0, 16.0, FPS), 0);
        // 81 frames at 16 per second: 5 s of video, 126 frames read, 5.04 s of sound.
        assert!((frames_read(81, 16.0, FPS) as f64 / FPS - 5.04).abs() < 1e-9);
    }

    #[test]
    fn the_name_keeps_its_time() {
        assert_eq!(without_counter("20261202-160431_00001_"), "20261202-160431");
        assert_eq!(without_counter("bench-face480l-sage_00001_"), "bench-face480l-sage");
        assert_eq!(without_counter("my_video"), "my_video");
    }

    /// The graph reads and writes at 25 frames per second, and a new input of a node gets its
    /// declared default.
    #[test]
    fn the_graph_is_complete() {
        let models = Models { model: "m.safetensors".into(), vae: "v".into(), synchformer: "s".into(), clip: "c".into() };
        let mut api = graph(&models, "C:/a.mp4", 5.04, "rain", NEGATIVE, 7, "po/x-sound", 4.5);
        assert_eq!(api["1"]["inputs"]["force_rate"], 25.0);
        assert_eq!(api["5"]["inputs"]["fps"], 25.0);
        assert_eq!(api["4"]["inputs"]["duration"], 5.04);
        let info = json!({"VHS_LoadVideoPath": {"input": {"required": {
            "video": ["STRING", {}], "force_rate": ["FLOAT", {"default": 0}], "format": [["AnimateDiff", "Mochi"], {}], "new_one": ["INT", {"default": 3}]
        }}}});
        fill_defaults(&mut api, &info);
        assert_eq!(api["1"]["inputs"]["format"], "AnimateDiff");
        assert_eq!(api["1"]["inputs"]["new_one"], 3);
        assert_eq!(api["1"]["inputs"]["force_rate"], 25.0, "what is given stays");
    }
}
