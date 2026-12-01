//! Every engine of this PC in one look, for the phone and the first start: the two Po drives
//! itself (llama.cpp, Strata), as `/engines` finds them, and the ones people install beside
//! (Ollama, LM Studio, vLLM, Unsloth Studio), installed or serving. Meant to answer in under two
//! seconds: the disk and the ports are asked at the same time.

use std::path::{Path, PathBuf};
use std::time::Instant;

use po_wire::EngineInfo;

/// What was found, and how long it took (milliseconds).
pub async fn survey() -> (Vec<EngineInfo>, u64) {
    let started = Instant::now();
    let (ours, loaded, others) = tokio::join!(
        async { tokio::task::spawn_blocking(ours).await.ok() },
        crate::running::loaded(),
        async { tokio::task::spawn_blocking(installed_others).await.unwrap_or_default() },
    );
    // A Strata configured on a port of its own: asked too.
    let strata_live = match &ours {
        Some(o) => po_local::strata::probe(&o.strata.install.iter().flat_map(|i| i.configs.iter().map(|c| c.port)).collect::<Vec<_>>()).await,
        None => Vec::new(),
    };
    let mut engines: Vec<EngineInfo> = Vec::new();
    let serving = |engine: &str| -> (Vec<u16>, Vec<String>) {
        let mine: Vec<&po_wire::LoadedModel> = loaded.iter().filter(|m| m.engine.eq_ignore_ascii_case(engine)).collect();
        let mut ports: Vec<u16> = mine.iter().map(|m| m.port).collect();
        ports.sort_unstable();
        ports.dedup();
        (ports, mine.iter().map(|m| m.id.clone()).collect())
    };

    if let Some(scanned) = &ours {
        // llama.cpp: its binary, and every GGUF file Po found (it can run any of them).
        let (ports, live) = serving("llama.cpp");
        if scanned.llama.located.is_some() || !ports.is_empty() {
            engines.push(EngineInfo {
                kind: "llama.cpp".into(),
                name: "llama.cpp".into(),
                path: scanned.llama.located.as_ref().map(|l| l.path.display().to_string()),
                version: scanned.llama_version.clone(),
                ports,
                loaded: live,
                models: scanned.gguf.clone(),
                recommended: true,
            });
        }
        // Strata: its install, the models its configurations run.
        let (mut ports, mut live) = serving("strata");
        for s in strata_live.iter().filter(|s| s.loaded) {
            if !ports.contains(&s.port) {
                ports.push(s.port);
            }
            if !live.contains(&s.model) {
                live.push(s.model.clone());
            }
        }
        if let Some(install) = &scanned.strata.install {
            let mut models: Vec<String> = install.configs.iter().filter(|c| c.missing.is_empty()).map(|c| c.model_name.clone()).collect();
            models.dedup();
            engines.push(EngineInfo {
                kind: "strata".into(),
                name: "Strata".into(),
                path: Some(install.dir.display().to_string()),
                version: install.product.clone().or(install.version.clone()),
                ports,
                loaded: live,
                models,
                recommended: true,
            });
        } else if !ports.is_empty() {
            engines.push(EngineInfo { kind: "strata".into(), name: "Strata".into(), ports, loaded: live, recommended: true, ..Default::default() });
        }
    }

    for mut other in others {
        let (ports, live) = serving(&other.name);
        other.ports = ports;
        other.loaded = live;
        engines.push(other);
    }
    // Serving without an install found (another machine's folder, a container): still there.
    for name in ["Ollama", "LM Studio", "vLLM"] {
        let (ports, live) = serving(name);
        if !ports.is_empty() && !engines.iter().any(|e| e.name == name) {
            engines.push(EngineInfo { kind: kind_of(name).into(), name: name.into(), ports, loaded: live, ..Default::default() });
        }
    }
    (engines, started.elapsed().as_millis() as u64)
}

/// The two engines Po drives, found as `/engines` finds them; the GGUF files by name only (their
/// headers, read for `/engines`, take seconds).
struct Ours {
    llama: po_local::llama::Detection,
    llama_version: Option<String>,
    strata: po_local::strata::Detection,
    gguf: Vec<String>,
}

fn ours() -> Ours {
    let prefs = po_local::prefs::LocalPrefs::load();
    let llama = po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs));
    let llama_version = llama.located.as_ref().and_then(|l| po_local::llama::version(&l.path, std::time::Duration::from_millis(1500)));
    let strata = po_local::strata::detect(&crate::engines_ui::strata_choice(&prefs), &po_local::strata::Places::system());
    let mut gguf: Vec<String> = po_local::catalog::gguf_files_in(&po_local::catalog::search_roots_with(&prefs))
        .iter()
        // A model in several files counts once, by its first.
        .filter(|p| !file_name(p).contains("-of-") || file_name(p).contains("-00001-of-"))
        .map(|p| file_name(p).trim_end_matches(".gguf").to_owned())
        .collect();
    gguf.sort();
    gguf.dedup();
    Ours { llama, llama_version, strata, gguf }
}

fn kind_of(name: &str) -> &'static str {
    match name {
        "Ollama" => "ollama",
        "LM Studio" => "lmstudio",
        "vLLM" => "vllm",
        _ => "unsloth",
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

fn programs() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs"))
}

/// The first `name` (an executable) in the PATH.
fn in_path(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&file)).find(|p| p.is_file())
}

/// The engines besides llama.cpp and Strata, from their usual install places and model folders.
fn installed_others() -> Vec<EngineInfo> {
    let mut found = Vec::new();
    if let Some(engine) = ollama() {
        found.push(engine);
    }
    if let Some(engine) = lm_studio() {
        found.push(engine);
    }
    if let Some(path) = in_path("vllm") {
        found.push(EngineInfo { kind: "vllm".into(), name: "vLLM".into(), path: Some(path.display().to_string()), ..Default::default() });
    }
    if let Some(engine) = unsloth() {
        found.push(engine);
    }
    found
}

fn ollama() -> Option<EngineInfo> {
    let exe = programs().map(|p| p.join("Ollama").join("ollama.exe")).filter(|p| p.is_file()).or_else(|| in_path("ollama"))?;
    // Its models: manifests/<registry>/<namespace>/<name>/<tag>, or where OLLAMA_MODELS says.
    let root = std::env::var_os("OLLAMA_MODELS").map(PathBuf::from).or_else(|| home().map(|h| h.join(".ollama").join("models")));
    let models = root.map(|r| ollama_models(&r.join("manifests"))).unwrap_or_default();
    Some(EngineInfo { kind: "ollama".into(), name: "Ollama".into(), path: Some(exe.display().to_string()), models, ..Default::default() })
}

/// Ollama's models as it names them: `qwen3:8b`, `someone/coder:latest`.
fn ollama_models(manifests: &Path) -> Vec<String> {
    let mut models = Vec::new();
    for registry in dirs(manifests) {
        for namespace in dirs(&registry) {
            for name in dirs(&namespace) {
                for tag in files(&name) {
                    let ns = file_name(&namespace);
                    let model = format!("{}:{}", file_name(&name), file_name(&tag));
                    models.push(if ns == "library" { model } else { format!("{ns}/{model}") });
                }
            }
        }
    }
    models
}

fn lm_studio() -> Option<EngineInfo> {
    let app = programs().map(|p| p.join("LM Studio")).filter(|p| p.is_dir());
    let home = home()?;
    let settings = home.join(".lmstudio").join("settings.json");
    if app.is_none() && !settings.is_file() {
        return None;
    }
    // Its models: <folder>/<publisher>/<model>/*.gguf, the folder in its settings.
    let folder = std::fs::read_to_string(&settings)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["downloadsFolder"].as_str().map(PathBuf::from))
        .unwrap_or_else(|| home.join(".lmstudio").join("models"));
    let mut models = Vec::new();
    for publisher in dirs(&folder) {
        for model in dirs(&publisher) {
            if files(&model).iter().any(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("gguf"))) {
                models.push(format!("{}/{}", file_name(&publisher), file_name(&model)));
            }
        }
    }
    Some(EngineInfo {
        kind: "lmstudio".into(),
        name: "LM Studio".into(),
        path: app.or(Some(home.join(".lmstudio"))).map(|p| p.display().to_string()),
        models,
        ..Default::default()
    })
}

fn unsloth() -> Option<EngineInfo> {
    let path = programs()
        .and_then(|p| dirs(&p).into_iter().find(|d| file_name(d).to_lowercase().contains("unsloth")))
        .or_else(|| in_path("unsloth"))?;
    Some(EngineInfo { kind: "unsloth".into(), name: "Unsloth Studio".into(), path: Some(path.display().to_string()), ..Default::default() })
}

fn dirs(dir: &Path) -> Vec<PathBuf> {
    entries(dir, true)
}

fn files(dir: &Path) -> Vec<PathBuf> {
    entries(dir, false)
}

fn entries(dir: &Path, folders: bool) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = read.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir() == folders)).map(|e| e.path()).collect();
    out.sort();
    out
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_names_its_models_as_it_shows_them() {
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("manifests").join("registry.ollama.ai").join("library").join("qwen3");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("8b"), "{}").unwrap();
        let other = root.path().join("manifests").join("registry.ollama.ai").join("someone").join("coder");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("latest"), "{}").unwrap();
        assert_eq!(ollama_models(&root.path().join("manifests")), vec!["qwen3:8b".to_owned(), "someone/coder:latest".to_owned()]);
    }

    /// Run by hand on a PC: `cargo test -p po engines_survey -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn the_survey_of_this_pc() {
        let (engines, millis) = survey().await;
        for e in &engines {
            println!("{} {:?} {:?} ports {:?} loaded {:?} models {}", e.name, e.version, e.path, e.ports, e.loaded, e.models.len());
        }
        println!("{millis} ms");
        assert!(millis < 2000, "{millis} ms");
    }
}

