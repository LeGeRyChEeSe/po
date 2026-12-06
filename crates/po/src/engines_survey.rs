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
    let (ours, loaded, others, latest, llama_versions) = tokio::join!(
        async { tokio::task::spawn_blocking(ours).await.ok() },
        crate::running::loaded(),
        async { tokio::task::spawn_blocking(installed_others).await.unwrap_or_default() },
        latest_releases(),
        async { tokio::task::spawn_blocking(crate::engine_installs::llama_versions).await.unwrap_or_default() },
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
        // As people read them ("Qwen3.8 Flash Next"), or as the user named them.
        (ports, mine.iter().map(|m| po_tui::model_label(&m.id)).collect())
    };

    if let Some(scanned) = &ours {
        // llama.cpp: its binary, and every GGUF file Po found (it can run any of them).
        let (ports, live) = serving("llama.cpp");
        // Shown on Windows even when absent: Po can install it.
        if scanned.llama.located.is_some() || !ports.is_empty() || cfg!(windows) {
            engines.push(EngineInfo {
                kind: "llama.cpp".into(),
                name: "llama.cpp".into(),
                path: scanned.llama.located.as_ref().map(|l| l.path.display().to_string()),
                version: scanned.llama_version.clone(),
                ports,
                loaded: live,
                models: scanned.gguf.clone(),
                recommended: true,
                installs: po_local::install::installs(po_local::install::LLAMA)
                    .into_iter()
                    .map(|i| po_wire::EngineInstallInfo {
                        folder: i.folder,
                        release: i.receipt.release,
                        build: i.receipt.build,
                        backend: i.receipt.backend,
                        bytes: i.bytes,
                        active: i.active,
                    })
                    .collect(),
                uses_po: matches!(scanned.llama.located.as_ref().map(|l| l.origin), Some(po_local::llama::Origin::Po)),
                installable: cfg!(windows),
                auto_update: crate::engine_installs::auto_update("llama.cpp"),
                versions: llama_versions.clone(),
                ..Default::default()
            });
        }
        // Strata: its install, the models its configurations run.
        let (mut ports, mut live) = serving("strata");
        for s in strata_live.iter().filter(|s| s.loaded) {
            if !ports.contains(&s.port) {
                ports.push(s.port);
            }
            let label = po_tui::model_label(&s.model);
            if !live.contains(&label) {
                live.push(label);
            }
        }
        // The Strata versions Po installed itself, in its own folder.
        let strata_installs: Vec<po_wire::EngineInstallInfo> = po_local::install::installs(po_local::install::STRATA)
            .into_iter()
            .map(|i| po_wire::EngineInstallInfo { folder: i.folder, release: i.receipt.release, build: i.receipt.build, backend: i.receipt.backend, bytes: i.bytes, active: i.active })
            .collect();
        // The version in use: Po's own when Po starts its Strata, else the user's.
        let po_strata_release = crate::engine_installs::uses_po_strata()
            .then(|| strata_installs.iter().find(|i| i.active).map(|i| i.release.trim_start_matches('v').to_owned()))
            .flatten();
        if let Some(install) = &scanned.strata.install {
            let mut models: Vec<String> = install.configs.iter().filter(|c| c.missing.is_empty()).map(|c| c.model_name.clone()).collect();
            models.dedup();
            engines.push(EngineInfo {
                kind: "strata".into(),
                name: "Strata".into(),
                path: Some(install.dir.display().to_string()),
                version: po_strata_release.clone().or(install.product.clone()).or(install.version.clone()),
                ports,
                loaded: live,
                models,
                recommended: true,
                suggested: strata_suggested(&install.dir),
                versions: crate::engine_installs::strata_versions(Some(&install.dir), install.product.clone().or(install.version.clone())),
                installs: strata_installs,
                installable: cfg!(any(windows, target_os = "linux")),
                ..Default::default()
            });
        } else if !ports.is_empty() || !strata_installs.is_empty() || cfg!(windows) {
            // Not installed by the user: still shown, Po can install it in its own folder.
            engines.push(EngineInfo {
                kind: "strata".into(),
                name: "Strata".into(),
                version: po_strata_release,
                ports,
                loaded: live,
                recommended: true,
                versions: crate::engine_installs::strata_versions(None, None),
                installs: strata_installs,
                installable: cfg!(any(windows, target_os = "linux")),
                ..Default::default()
            });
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
    // ComfyUI, which the Studio drives: the one set up (Po's or the user's) and Po's versions.
    let comfy_installs = po_local::install::installs(po_local::install::COMFY);
    let config = crate::video::load_config();
    if config.is_some() || !comfy_installs.is_empty() || cfg!(windows) {
        let dir = config.as_ref().map(|c| c.comfy_dir.clone()).filter(|d| !d.is_empty());
        engines.push(EngineInfo {
            kind: "comfyui".into(),
            name: "ComfyUI".into(),
            version: dir.as_deref().and_then(crate::video::comfy_version),
            uses_po: dir.as_deref().is_some_and(|d| Path::new(d).starts_with(po_local::install::root())),
            path: dir,
            recommended: true,
            installable: cfg!(windows),
            auto_update: crate::engine_installs::auto_update("comfyui"),
            installs: comfy_installs
                .into_iter()
                .map(|i| po_wire::EngineInstallInfo { folder: i.folder, release: i.receipt.release, build: i.receipt.build, backend: i.receipt.backend, bytes: i.bytes, active: i.active })
                .collect(),
            ..Default::default()
        });
    }
    // What Po recommends: the release checked, and whether the one installed is it.
    for engine in engines.iter_mut().filter(|e| e.recommended) {
        let key = match engine.kind.as_str() {
            "strata" => "strata",
            "comfyui" => "comfyui",
            _ => "llama-cpp",
        };
        if let Some(c) = certified_release(key) {
            engine.certified_ok = engine.version.as_deref().is_some_and(|v| v == c.matches || v.contains(&c.matches));
            engine.certified = Some(c.release);
        }
        engine.latest = latest.get(key).cloned();
        if key == "llama-cpp" {
            engine.newest = latest.get("llama-cpp-newest").cloned();
        }
    }
    (engines, started.elapsed().as_millis() as u64)
}

/// A recommended engine's checked release, from `certified.toml`.
pub struct Certified {
    pub release: String,
    /// What the installed engine reports for it.
    pub matches: String,
    pub repo: String,
    /// The SHA-256 of its files the maintainer checked, by file name.
    pub sha256: Vec<(String, String)>,
}

pub fn certified_release(key: &str) -> Option<Certified> {
    let table: toml::Table = include_str!("certified.toml").parse().ok()?;
    let entry = table.get(key)?;
    Some(Certified {
        release: entry.get("release")?.as_str()?.to_owned(),
        matches: entry.get("match")?.as_str()?.to_owned(),
        repo: entry.get("repo")?.as_str()?.to_owned(),
        sha256: entry
            .get("sha256")
            .and_then(|t| t.as_table())
            .map(|t| t.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect())
            .unwrap_or_default(),
    })
}

/// The latest stable release of each recommended engine, as GitHub names it ("latest" skips
/// pre-releases and nightlies). Kept six hours in `%APPDATA%/po/engines-latest.json`; asked in the
/// background of the survey, never more than a second and a half.
async fn latest_releases() -> std::collections::HashMap<String, String> {
    use std::collections::HashMap;
    let file = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("po").join("engines-latest.json"));
    let cached: Option<(u64, HashMap<String, String>)> = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Some((at, latest)) = &cached
        && now.saturating_sub(*at) < 6 * 3600
    {
        return latest.clone();
    }
    let Ok(client) = reqwest::Client::builder().timeout(std::time::Duration::from_millis(1500)).user_agent("po").build() else {
        return cached.map(|c| c.1).unwrap_or_default();
    };
    let ask = |key: &'static str| {
        let client = client.clone();
        async move {
            let repo = certified_release(key)?.repo;
            let release: serde_json::Value = client.get(format!("https://api.github.com/repos/{repo}/releases/latest")).send().await.ok()?.json().await.ok()?;
            let tag = release["tag_name"].as_str()?.to_owned();
            // Strata's tags carry a "v" its own version does not.
            Some((key.to_owned(), if key == "strata" { tag.trim_start_matches('v').to_owned() } else { tag }))
        }
    };
    // llama.cpp's newest build too (its stable releases are rare, its builds daily).
    let newest = {
        let client = client.clone();
        async move {
            let repo = certified_release("llama-cpp")?.repo;
            let list: serde_json::Value = client.get(format!("https://api.github.com/repos/{repo}/releases?per_page=1")).send().await.ok()?.json().await.ok()?;
            Some(("llama-cpp-newest".to_owned(), list[0]["tag_name"].as_str()?.to_owned()))
        }
    };
    let (strata, llama, comfy, newest) = tokio::join!(ask("strata"), ask("llama-cpp"), ask("comfyui"), newest);
    let latest: HashMap<String, String> = strata.into_iter().chain(llama).chain(comfy).chain(newest).collect();
    if latest.is_empty() {
        return cached.map(|c| c.1).unwrap_or_default();
    }
    if let Some(file) = file
        && let Ok(text) = serde_json::to_string(&(now, &latest))
    {
        let _ = std::fs::write(file, text);
    }
    latest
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

/// The models Strata recommends, as its README lists them under "Models": each family with its
/// first provider's choices. Read from the install itself, so a newer Strata brings its own list.
pub fn strata_suggested(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("README.md")).map(|text| suggested_in(&text)).unwrap_or_default()
}

fn suggested_in(readme: &str) -> Vec<String> {
    let Some(start) = readme.find("## Models") else { return Vec::new() };
    let section = &readme[start + 9..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let mut out = Vec::new();
    for block in section.split("<summary>").skip(1) {
        let Some(name) = block.split("<b>").nth(1).and_then(|b| b.split("</b>").next()) else { continue };
        let body = block.split("</summary>").nth(1).unwrap_or_default();
        // The first provider row of its table ("| **ISTA-DASLab · recommended** | Q2\_0, … |"), else
        // its first bold line ("**Unsloth:** UD-Q4_K_XL, …").
        let first = body.lines().map(str::trim).find(|l| l.starts_with("| **")).and_then(|row| {
            let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
            let provider = cells.first()?.trim_matches('*').split(" · ").next()?.trim().to_owned();
            let choices = cells.get(1)?.split(". ").next()?.replace('\\', "");
            Some(format!("{provider}: {choices}"))
        });
        let first = first.or_else(|| {
            body.lines().map(str::trim).find(|l| l.starts_with("**")).map(|l| {
                let l = l.replace("**", "").replace('\\', "");
                l.split(". ").next().unwrap_or(&l).to_owned()
            })
        });
        out.push(match first {
            Some(first) => format!("{} · {}", name.trim(), first),
            None => name.trim().to_owned(),
        });
    }
    out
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

    #[test]
    fn strata_says_which_models_it_recommends() {
        let readme = "intro\n## Models\n\nWe recommend.\n\n<details>\n<summary><img src=\"q.svg\"> &nbsp;<b>Qwen3.8-Flash-Next</b></summary>\n\n| Provider | Choices |\n| --- | --- |\n| **ISTA-DASLab · recommended** | Q2\\_0, IQ2\\_XS, IQ3\\_XXS. [Coder: IQ1\\_M](x) for coding. |\n| **Unsloth** | UD-IQ4\\_XS |\n</details>\n<details>\n<summary><b>Qwen3.6-35B-A3B</b></summary>\n\n**Unsloth:** UD-Q4_K_XL, Q8_0. These are the packs.\n</details>\n## Install\n<summary><b>Not a model</b></summary>\n";
        assert_eq!(
            suggested_in(readme),
            vec!["Qwen3.8-Flash-Next · ISTA-DASLab: Q2_0, IQ2_XS, IQ3_XXS".to_owned(), "Qwen3.6-35B-A3B · Unsloth: UD-Q4_K_XL, Q8_0".to_owned()]
        );
        assert_eq!(certified_release("strata").map(|c| c.release).as_deref(), Some("0.2.11"));
        let llama = certified_release("llama-cpp").unwrap();
        assert_eq!(llama.release, "v1.1.0");
        // The nightly installed here is not the release; the release's own binary is.
        assert!(!"1.1.0-dev (build 12894, commit ba16f3f8c)".contains(&llama.matches));
        assert!("1.1.0-dev (build 12774, commit 171527522)".contains(&llama.matches));
    }

    /// Run by hand on a PC: `cargo test -p po engines_survey -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn the_survey_of_this_pc() {
        let (engines, millis) = survey().await;
        for e in &engines {
            println!("{} {:?} ports {:?} loaded {:?} models {} certified {:?} ok {} latest {:?}", e.name, e.version, e.ports, e.loaded, e.models.len(), e.certified, e.certified_ok, e.latest);
        }
        println!("{millis} ms");
        assert!(millis < 2000, "{millis} ms");
    }
}


#[cfg(test)]
mod strata_shown_tests {
    /// On this PC: the Strata version shown is the one Po starts (`cargo test -- --ignored`).
    #[tokio::test]
    #[ignore]
    async fn the_strata_shown_is_the_one_used() {
        let (engines, _) = super::survey().await;
        let strata = engines.iter().find(|e| e.kind == "strata").expect("strata");
        println!("version {:?} | uses po {} | versions {:?}", strata.version, crate::engine_installs::uses_po_strata(), strata.versions.iter().map(|v| (v.version.clone(), v.by_po, v.active)).collect::<Vec<_>>());
    }
}
