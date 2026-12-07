//! The engines Po installs itself (see [`po_local::install`]): installing the version Po checked or
//! the latest stable one, choosing the one used, going back, removing - from the terminal
//! (`po engines …`) and from the phone (through the service).

use po_i18n::t;
use po_local::install::{self, LLAMA, Stage};

/// What the user may ask for: the checked release (default), the latest stable one, or one
/// build by its tag (`b12973`: a model newer than the stable release, tried on purpose).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    Checked,
    Latest,
    /// The newest build published (a nightly): the latest changes, not checked by anyone yet.
    Newest,
    Build(String),
}

impl Which {
    pub fn parse(word: Option<&str>) -> Self {
        match word.map(str::to_lowercase).as_deref() {
            Some("latest" | "derniere" | "dernière" | "last") => Which::Latest,
            Some("newest" | "nightly" | "recente" | "récente" | "plus-recente") => Which::Newest,
            Some(tag) if install::is_build_tag(tag) => Which::Build(tag.to_owned()),
            _ => Which::Checked,
        }
    }
}

/// `Newest` as the build it is now (`b13007`): asked once, so that what is announced and what is
/// installed are the same build (they are published several times a day).
async fn resolve_newest(which: Which) -> Result<Which, String> {
    if !matches!(which, Which::Newest) {
        return Ok(which);
    }
    let certified = crate::engines_survey::certified_release("llama-cpp").ok_or("no checked release in this Po")?;
    install::newest_tag(&certified.repo).await.map(Which::Build)
}

/// The plan for this machine: files, sizes, checksums.
pub async fn plan(which: Which) -> Result<install::Plan, String> {
    let certified = crate::engines_survey::certified_release("llama-cpp").ok_or("no checked release in this Po")?;
    let backend = install::backend_for(install::nvidia_driver(), false);
    match which {
        Which::Checked => install::plan_llama(&certified.repo, Some(&certified.release), backend, &certified.sha256).await,
        Which::Latest => install::plan_llama(&certified.repo, None, backend, &[]).await,
        Which::Newest => {
            let tag = install::newest_tag(&certified.repo).await?;
            install::plan_llama(&certified.repo, Some(&tag), backend, &[]).await
        }
        Which::Build(tag) => install::plan_llama(&certified.repo, Some(&tag), backend, &[]).await,
    }
}

/// Installs and makes it the one Po uses: `source = po` in the engine's settings.
pub async fn install_llama(which: Which, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync)) -> Result<install::Install, String> {
    install_llama_as(which, progress, true).await
}

/// Installs; `take_over`: Po's version is then used before the one found on the PC (an update
/// of Po's own version leaves that choice as the user made it).
async fn install_llama_as(which: Which, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync), take_over: bool) -> Result<install::Install, String> {
    install::adopt_existing();
    let plan = plan(which).await?;
    let installed = install::install_llama(&plan, progress).await?;
    if take_over {
        prefer_po(true);
    }
    Ok(installed)
}

/// Po's own version used first (`true`), or found as usual again.
pub fn prefer_po(on: bool) {
    let mut prefs = po_local::prefs::LocalPrefs::load();
    prefs.engine_mut(po_local::prefs::LLAMA_CPP).source = on.then(|| "po".to_owned());
    let _ = prefs.save();
}

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Downloading => t!("installs.stage.downloading"),
        Stage::Verifying => t!("installs.stage.verifying"),
        Stage::Extracting => t!("installs.stage.extracting"),
        Stage::Testing => t!("installs.stage.testing"),
        Stage::Activating => t!("installs.stage.activating"),
        Stage::Done => t!("installs.stage.done"),
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.0}", bytes as f64 / 1_048_576.0)
}

/// `po engines …`: `list` (default), `install [latest]`, `use <version>`, `back`, `remove <version>`, `outside`.
pub async fn command(argument: Option<&str>) -> Result<(), String> {
    install::adopt_existing();
    let words: Vec<&str> = argument.unwrap_or("").split_whitespace().collect();
    // `llama` / `llama.cpp` before the verb is accepted (the only engine Po installs yet).
    let words: Vec<&str> = words.into_iter().filter(|w| !matches!(w.to_lowercase().as_str(), "llama" | "llama.cpp" | "llama-cpp")).collect();
    match words.as_slice() {
        [] | ["list" | "liste"] => {
            let installs = install::installs(LLAMA);
            if installs.is_empty() {
                println!("{}", t!("installs.none"));
            }
            for i in &installs {
                let mark = if i.active { "●" } else { " " };
                println!("{mark} {:<34} {} · {} · {} Mo", i.folder, i.receipt.build, i.receipt.backend, mib(i.bytes));
            }
            let source = po_local::prefs::LocalPrefs::load().engine(po_local::prefs::LLAMA_CPP).source.clone();
            println!("\n{}", if source.as_deref() == Some("po") { t!("installs.used_po") } else { t!("installs.used_outside") });
            println!("{}", t!("installs.usage"));
            Ok(())
        }
        ["install" | "installer", rest @ ..] => {
            let which = resolve_newest(Which::parse(rest.first().copied())).await?;
            let plan = plan(which.clone()).await?;
            if install::installs(LLAMA).iter().any(|i| i.folder == plan.folder()) {
                println!("{}", t!("installs.already", folder = plan.folder()));
            } else {
                println!("{}", t!("installs.planned", folder = plan.folder(), size = mib(plan.bytes())));
            }
            let last = std::sync::Mutex::new(None::<Stage>);
            let installed = install_llama(which, &|stage, done, total| {
                let mut seen = last.lock().unwrap_or_else(|e| e.into_inner());
                if stage == Stage::Downloading {
                    print!("\r  {} {} / {} Mo   ", stage_name(stage), mib(done), mib(total));
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                } else if *seen != Some(stage) {
                    println!("\n  {}", stage_name(stage));
                }
                *seen = Some(stage);
            })
            .await?;
            println!("{}", t!("installs.installed", folder = installed.folder, path = installed.path.display()));
            Ok(())
        }
        ["use" | "utiliser", folder] => {
            install::use_version(LLAMA, folder)?;
            prefer_po(true);
            println!("{}", t!("installs.now_used", folder = folder));
            Ok(())
        }
        ["back" | "retour" | "rollback"] => {
            let folder = install::rollback(LLAMA)?;
            prefer_po(true);
            println!("{}", t!("installs.now_used", folder = folder));
            Ok(())
        }
        ["remove" | "supprimer", folder] => {
            install::remove(LLAMA, folder)?;
            println!("{}", t!("installs.removed", folder = folder));
            Ok(())
        }
        ["outside" | "exterieur" | "extérieur"] => {
            prefer_po(false);
            println!("{}", t!("installs.used_outside"));
            Ok(())
        }
        ["strata", "install" | "installer", rest @ ..] => install_strata_now(rest.first().copied()).await,
        // Where the Strata Po installed downloads and prepares models (a disk with room).
        ["strata", "data" | "donnees" | "données"] => {
            println!("{}", t!("installs.strata.data_is", dir = install::strata_data_dir().display()));
            Ok(())
        }
        ["strata", "data" | "donnees" | "données", _, ..] => {
            // The folder as typed (spaces kept, nothing dropped), made absolute: a relative one
            // would land in whatever folder each process of Po runs from.
            let raw = argument.unwrap_or("").trim_start();
            let raw = raw.split_once(char::is_whitespace).map(|(_, r)| r.trim_start()).unwrap_or("");
            let raw = raw.split_once(char::is_whitespace).map(|(_, r)| r.trim()).unwrap_or("");
            let dir = std::path::absolute(raw.trim_matches('"')).map_err(|e| format!("{raw}: {e}"))?;
            // Never the user's own Strata (its folder, its data): Po's Strata writes its packs,
            // engines and checks there.
            if let Some(theirs) = user_strata_folders().into_iter().find(|t| dir.starts_with(t) || t.starts_with(&dir)) {
                return Err(t!("installs.strata.data_theirs", dir = theirs.display()).to_owned());
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let mut prefs = po_local::prefs::LocalPrefs::load();
            prefs.engine_mut("strata").po_data_dir = Some(dir.clone());
            prefs.save().map_err(|e| e.to_string())?;
            println!("{}", t!("installs.strata.data_set", dir = dir.display()));
            Ok(())
        }
        // A model downloaded and prepared by the Strata Po installed (Strata's own builds, its
        // Qwen4 tiers): started once to prepare it, stopped, then in Po's list of models.
        ["strata", "add" | "ajouter", size, rest @ ..] => add_strata_model(size, rest.first().copied()).await,
        // Which Strata Po starts: the one it installed, or the user's own.
        ["strata", "versions"] => {
            for i in install::installs(install::STRATA) {
                let mark = if i.active { "●" } else { " " };
                println!("{mark} {:<34} Strata {} · {} Mo", i.folder, i.receipt.release, i.bytes >> 20);
            }
            Ok(())
        }
        ["strata", "back" | "retour" | "rollback"] => {
            let folder = install::rollback(install::STRATA)?;
            println!("{}", use_strata_version(&folder)?);
            Ok(())
        }
        ["strata", "use" | "utiliser", which] if !matches!(*which, "po" | "mine" | "moi") => {
            println!("{}", use_strata_version(which)?);
            Ok(())
        }
        ["strata", "use" | "utiliser", which] => {
            let path = match *which {
                "po" => install::installs(install::STRATA).into_iter().find(|i| i.active).map(|i| i.path.display().to_string()).ok_or_else(|| t!("installs.none").to_owned())?,
                _ => String::from("mine"),
            };
            println!("{}", select_strata(&path)?);
            Ok(())
        }
        ["versions"] => {
            for (i, v) in llama_versions().iter().enumerate() {
                let mark = if v.active { "●" } else { " " };
                let by = if v.by_po { t!("installs.select.by_po") } else { t!("installs.select.by_you") };
                println!("{mark} [{}] {} · {by}\n      {}", i + 1, v.version.as_deref().unwrap_or("?"), v.path);
            }
            Ok(())
        }
        ["pick" | "choisir", n] => {
            let versions = llama_versions();
            let chosen = n.parse::<usize>().ok().and_then(|i| versions.get(i.wrapping_sub(1))).ok_or_else(|| t!("installs.usage").to_owned())?;
            println!("{}", select_llama(&chosen.path)?);
            Ok(())
        }
        ["auto", state, rest @ ..] if matches!(*state, "on" | "off") => {
            println!("{}", set_auto_update(rest.first().copied().unwrap_or("llama.cpp"), *state == "on")?);
            Ok(())
        }
        _ => Err(t!("installs.usage").to_owned()),
    }
}

// ---- From the phone, through the service ----

/// The install the service runs, for the phone to follow (one at a time).
static TASK: std::sync::Mutex<Option<po_wire::EngineTaskInfo>> = std::sync::Mutex::new(None);

fn stage_key(stage: Stage) -> &'static str {
    match stage {
        Stage::Downloading => "downloading",
        Stage::Verifying => "verifying",
        Stage::Extracting => "extracting",
        Stage::Testing => "testing",
        Stage::Activating => "activating",
        Stage::Done => "done",
    }
}

/// Where the install stands.
pub fn task() -> Option<po_wire::EngineTaskInfo> {
    TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Starts an install in the background of the service; it goes on if the phone leaves.
pub fn start(which: Which) -> Result<(), String> {
    start_as(which, true)
}

/// [`start`], Po's version taking over the one found on the PC or not (`take_over`).
fn start_as(which: Which, take_over: bool) -> Result<(), String> {
    {
        let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err(t!("installs.busy").to_owned());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "llama.cpp".into(), stage: "downloading".into(), ..Default::default() });
    }
    tokio::spawn(async move {
        let outcome = async {
            // The newest build named once: the task and the install are the same build.
            let which = resolve_newest(which).await?;
            let plan = plan(which.clone()).await?;
            if let Some(t) = TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                t.folder = plan.folder();
                t.total_bytes = plan.bytes();
            }
            install_llama_as(which, &|stage, done, total| {
                if let Some(t) = TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.stage = stage_key(stage).into();
                    t.done_bytes = done;
                    t.total_bytes = total;
                }
            }, take_over)
            .await
        }
        .await;
        if let Some(t) = TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            match outcome {
                Ok(installed) => {
                    t.stage = "done".into();
                    t.folder = installed.folder;
                }
                Err(error) => {
                    t.stage = "failed".into();
                    t.error = Some(error);
                }
            }
        }
    });
    Ok(())
}

/// Uses a version (or the engine found on the PC again, with none).
pub fn use_from_phone(folder: Option<&str>) -> Result<String, String> {
    match folder {
        Some(folder) => {
            install::use_version(LLAMA, folder)?;
            prefer_po(true);
            Ok(t!("installs.now_used", folder = folder).to_owned())
        }
        None => {
            prefer_po(false);
            Ok(t!("installs.used_outside").to_owned())
        }
    }
}

// ---- Models ----

/// The model to download: the card asked for (`id` or part of its name) or the best this PC can
/// run, at the quantization asked for or the one advised for this PC.
pub fn model_to_fetch(query: Option<&str>, quant: Option<&str>) -> Result<(&'static po_local::recommend::Card, &'static po_local::recommend::Quant), String> {
    use po_local::recommend::{self, LLAMA_CARDS};
    let capacity = recommend::Capacity::of(&po_local::Hardware::detect());
    let card: &'static recommend::Card = match query.map(str::to_lowercase) {
        Some(q) => LLAMA_CARDS
            .iter()
            .copied()
            .find(|c| c.id == q || c.name.to_lowercase().contains(&q))
            .ok_or_else(|| t!("models.unknown", name = q).to_owned())?,
        None => recommend::advise(&capacity, &[], false)
            .into_iter()
            .find(|a| a.fit.usable() && a.card.engine == recommend::Engine::LlamaCpp)
            .map(|a| a.card)
            .ok_or_else(|| t!("models.none_fits").to_owned())?,
    };
    let quant = match quant {
        Some(name) => card.quants.iter().find(|q| q.name.eq_ignore_ascii_case(name)).ok_or_else(|| t!("models.unknown_quant", quant = name).to_owned())?,
        None => recommend::advise_llama(card, &capacity).0,
    };
    Ok((card, quant))
}

/// Downloads a model into the models folder; that folder is added to llama.cpp's when it is Po's own.
pub async fn download_model(query: Option<&str>, quant: Option<&str>, progress: &(dyn Fn(u64, u64) + Send + Sync)) -> Result<std::path::PathBuf, String> {
    let (card, quant) = model_to_fetch(query, quant)?;
    let into = po_local::fetch::models_dir();
    let path = po_local::fetch::download(card.repo, quant.file, &into, progress).await?;
    let mut prefs = po_local::prefs::LocalPrefs::load();
    if prefs.add_models_dir(&into.display().to_string()) {
        let _ = prefs.save();
    }
    Ok(path)
}

/// `po models download [model] [quant]`.
pub async fn models_command(argument: Option<&str>) -> Result<(), String> {
    let words: Vec<&str> = argument.unwrap_or("").split_whitespace().collect();
    match words.as_slice() {
        ["download" | "telecharger" | "télécharger", rest @ ..] => {
            let (card, quant) = model_to_fetch(rest.first().copied(), rest.get(1).copied())?;
            println!("{}", t!("models.downloading", model = card.name, quant = quant.name, size = mib(quant.bytes), dir = po_local::fetch::models_dir().display()));
            let path = download_model(rest.first().copied(), rest.get(1).copied(), &|done, total| {
                print!("\r  {} / {} Mo   ", mib(done), mib(total));
                let _ = std::io::Write::flush(&mut std::io::stdout());
            })
            .await?;
            println!("\n{}", t!("models.downloaded", path = path.display()));
            Ok(())
        }
        _ => {
            println!("{}", t!("models.usage"));
            for card in po_local::recommend::LLAMA_CARDS {
                let names: Vec<&str> = card.quants.iter().map(|q| q.name).collect();
                println!("  {:<18} {}  ({})", card.id, card.name, names.join(", "));
            }
            Ok(())
        }
    }
}

/// The GGUF file names in the user's models folders (a few levels down).
fn gguf_on_pc() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, depth: u8, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && depth > 0 {
                walk(&path, depth - 1, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    let mut dirs: Vec<std::path::PathBuf> = po_local::prefs::LocalPrefs::load().llama_models_dirs().into_iter().map(Into::into).collect();
    dirs.push(po_local::fetch::models_dir());
    for dir in dirs {
        walk(&dir, 3, &mut out);
    }
    out
}

/// Whether `path` on the PC is the file `name` of `repo`: the same name (the model and its
/// quantization), from the same publisher - one its folders name, or one they do not tell. The
/// same file of another publisher (its folders say whose) is another model.
fn same_file(path: &std::path::Path, repo: &str, name: &str) -> bool {
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if !file.eq_ignore_ascii_case(name) {
        return false;
    }
    let owner = repo.split('/').next().unwrap_or(repo).to_lowercase();
    let folders = path.parent().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
    folders.contains(&owner) || crate::model_catalog::origin_of_path(path).is_none_or(|o| o.eq_ignore_ascii_case(&owner))
}

/// The llama.cpp models Po recommends for this PC, with the quantization advised here.
pub fn offers() -> Vec<po_wire::ModelOfferInfo> {
    use po_local::recommend;
    let hardware = po_local::Hardware::detect();
    let capacity = recommend::Capacity::of(&hardware);
    let on_pc: Vec<String> = gguf_on_pc().iter().filter_map(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).collect();
    let mut out: Vec<po_wire::ModelOfferInfo> = recommend::advise(&capacity, &on_pc, false)
        .into_iter()
        .filter(|a| a.card.engine == recommend::Engine::LlamaCpp && a.fit.usable())
        .map(|a| po_wire::ModelOfferInfo {
            id: a.card.id.into(),
            name: a.card.name.into(),
            quant: a.quant.name.into(),
            bytes: a.quant.bytes,
            fit: a.fit.label().into(),
            about: po_i18n::text(a.card.about_key).to_owned(),
            installed: a.chosen_installed,
        })
        .collect();
    out.extend(strata_offers(&hardware));
    out
}

/// The models the Strata Po installed prepares itself, offered when it is installed and the PC has
/// the memory its experts need: a tier of a family (`compact` of `qwen4-35b-a3b`), downloaded and
/// prepared by Strata in Po's data folder. Their id: `strata:<family>:<size>`.
const STRATA_TIERS: &[(&str, &str, &str, u64)] = &[
    // Family, size, name shown, size on disk measured (bytes; 0 when not measured yet).
    ("qwen4-35b-a3b", "compact", "Qwen4 35B A3B Compact", 31 << 30),
];

pub fn strata_offers(hardware: &po_local::Hardware) -> Vec<po_wire::ModelOfferInfo> {
    if install::active_strata().is_none() || hardware.ram_total_mib < 48 * 1024 {
        return Vec::new();
    }
    let added = install::po_strata_configs();
    STRATA_TIERS
        .iter()
        .map(|(family, size, name, bytes)| po_wire::ModelOfferInfo {
            id: format!("strata:{family}:{size}"),
            name: (*name).to_owned(),
            quant: format!("Strata {size}"),
            bytes: *bytes,
            fit: t!("installs.strata.offer_fit").to_owned(),
            about: t!("installs.strata.offer_about").to_owned(),
            installed: added.iter().any(|c| c.po_launch.as_ref().is_some_and(|l| l.family == *family && l.size.eq_ignore_ascii_case(size))),
        })
        .collect()
}

/// The bytes under `dir`, to follow a download made by another program (Strata's).
fn dir_bytes(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_bytes(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        }).sum())
        .unwrap_or(0)
}

/// GGUF models on Hugging Face matching `query`: the first repositories, each model with its size
/// and where it would run on these cards, smallest first in each.
pub async fn search_models(query: &str) -> Result<Vec<po_wire::ModelFoundInfo>, String> {
    let query = query.trim();
    if query.len() < 2 {
        return Err(t!("models.search_short").to_owned());
    }
    let repos = po_local::fetch::search_gguf(query, 6).await?;
    let cards: Vec<u64> = po_local::Hardware::detect().gpus.iter().map(|g| g.vram_total_mib).collect();
    let on_pc = gguf_on_pc();
    let mut out = Vec::new();
    for repo in repos {
        let Ok(models) = po_local::fetch::gguf_models(&repo).await else { continue };
        for (file, bytes) in models.into_iter().take(8) {
            let name = file.rsplit('/').next().unwrap_or(&file).to_owned();
            out.push(po_wire::ModelFoundInfo {
                fit: crate::model_catalog::size_fit(bytes >> 20, &cards).to_owned(),
                installed: on_pc.iter().any(|p| same_file(p, &repo, &name)),
                repo: repo.clone(),
                file,
                bytes,
            });
        }
    }
    Ok(out)
}

/// Starts downloading one file of a repository (a split model whole) into the models folder,
/// followed as the model download is.
pub fn start_file_download(repo: String, file: String) -> Result<(), String> {
    start_files_download(vec![(repo, file)])
}

/// Downloads files of Hugging Face repositories one after the other (a pack's models), each
/// followed as kind `model`; a failure stops the ones after it.
pub fn start_files_download(files: Vec<(String, String)>) -> Result<(), String> {
    let name = |file: &str| file.rsplit('/').next().unwrap_or(file).to_owned();
    let Some((_, first)) = files.first() else { return Ok(()) };
    {
        let mut task = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err(t!("installs.busy").to_owned());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "model".into(), folder: name(first), stage: "downloading".into(), ..Default::default() });
    }
    tokio::spawn(async move {
        let into = po_local::fetch::models_dir();
        for (repo, file) in files {
            if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                *t = po_wire::EngineTaskInfo { kind: "model".into(), folder: name(&file), stage: "downloading".into(), ..Default::default() };
            }
            let outcome = po_local::fetch::download(&repo, &file, &into, &|done, total| {
                if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.done_bytes = done;
                    t.total_bytes = total;
                }
            })
            .await;
            if outcome.is_ok() {
                let mut prefs = po_local::prefs::LocalPrefs::load();
                if prefs.add_models_dir(&into.display().to_string()) {
                    let _ = prefs.save();
                }
                // Listed at once, not after the catalog's minute of cache.
                crate::model_catalog::forget();
            }
            let failed = outcome.is_err();
            if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                match outcome {
                    Ok(_) => t.stage = "done".into(),
                    Err(error) => {
                        t.stage = "failed".into();
                        t.error = Some(error);
                    }
                }
            }
            if failed {
                break;
            }
        }
    });
    Ok(())
}

/// Starts downloading a model in the background of the service (followed as kind `model`).
pub fn start_download(id: String, quant: Option<String>) -> Result<(), String> {
    // A model the Strata Po installed downloads and prepares itself.
    if let Some(rest) = id.strip_prefix("strata:") {
        let (family, size) = rest.split_once(':').ok_or("strata:<family>:<size>")?;
        let name = STRATA_TIERS.iter().find(|t| t.0 == family && t.1 == size).map_or_else(|| format!("{family} {size}"), |t| t.2.to_owned());
        let bytes = STRATA_TIERS.iter().find(|t| t.0 == family && t.1 == size).map_or(0, |t| t.3);
        {
            let mut task = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner());
            if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
                return Err(t!("installs.busy").to_owned());
            }
            *task = Some(po_wire::EngineTaskInfo { kind: "model".into(), folder: name, stage: "downloading".into(), total_bytes: bytes, ..Default::default() });
        }
        let (family, size) = (family.to_owned(), size.to_owned());
        tokio::spawn(async move {
            let outcome = add_strata_model_with(&size, Some(&family), &|done| {
                if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.done_bytes = done;
                    t.total_bytes = t.total_bytes.max(done);
                }
            })
            .await;
            if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                match outcome {
                    Ok(_) => t.stage = "done".into(),
                    Err(error) => {
                        t.stage = "failed".into();
                        t.error = Some(error);
                    }
                }
            }
        });
        return Ok(());
    }
    let (card, q) = model_to_fetch(Some(&id), quant.as_deref())?;
    {
        let mut task = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err(t!("installs.busy").to_owned());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "model".into(), folder: format!("{} {}", card.name, q.name), stage: "downloading".into(), total_bytes: q.bytes, ..Default::default() });
    }
    tokio::spawn(async move {
        let outcome = download_model(Some(&id), quant.as_deref(), &|done, total| {
            if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                t.done_bytes = done;
                t.total_bytes = total;
            }
        })
        .await;
        if let Some(t) = MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            match outcome {
                Ok(_) => t.stage = "done".into(),
                Err(error) => {
                    t.stage = "failed".into();
                    t.error = Some(error);
                }
            }
        }
    });
    Ok(())
}

static MODEL_TASK: std::sync::Mutex<Option<po_wire::EngineTaskInfo>> = std::sync::Mutex::new(None);

/// Where the model download stands.
pub fn model_task() -> Option<po_wire::EngineTaskInfo> {
    MODEL_TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---- ComfyUI, installed from the phone ----

static COMFY_TASK: std::sync::Mutex<Option<po_wire::EngineTaskInfo>> = std::sync::Mutex::new(None);

/// The Strata install the service runs, for the phone to follow.
static STRATA_TASK: std::sync::Mutex<Option<po_wire::EngineTaskInfo>> = std::sync::Mutex::new(None);

pub fn strata_task() -> Option<po_wire::EngineTaskInfo> {
    STRATA_TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Installs Strata in Po's folder, in the background: the version Po recommends (`release` none)
/// or the one named. The user's own Strata is left as it is.
pub fn start_strata_install(release: Option<String>) -> Result<(), String> {
    start_strata_install_then(release, false)
}

/// Installs a Strata release in Po's folder; `then_use`: once installed, it is the Strata Po starts
/// (a version the user chose by hand), the user's own install left as it is, one touch to go back.
pub fn start_strata_install_then(release: Option<String>, then_use: bool) -> Result<(), String> {
    let certified = crate::engines_survey::certified_release("strata").ok_or("no Strata release checked in this Po")?;
    let release = release.unwrap_or(certified.release);
    {
        let mut task = STRATA_TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err(t!("installs.busy").to_owned());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "strata".into(), stage: "downloading".into(), folder: format!("Strata {release}"), ..Default::default() });
    }
    let repo = certified.repo;
    tokio::spawn(async move {
        let outcome = async {
            let release = strata_release(&crate::engines_survey::certified_release("strata").ok_or("no Strata release checked in this Po")?, Some(release)).await?;
            let plan = install::plan_strata(&repo, &release).await?;
            if let Some(t) = STRATA_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                t.total_bytes = plan.bytes();
            }
            install::install_strata(&repo, &plan, &|stage, done, total| {
                if let Some(t) = STRATA_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.stage = stage_key(stage).into();
                    t.done_bytes = done;
                    t.total_bytes = total;
                }
            })
            .await
        }
        .await;
        if let Some(t) = STRATA_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            match outcome {
                Ok(installed) => {
                    t.stage = "done".into();
                    if then_use && let Err(error) = use_po_strata(&installed.folder) {
                        t.stage = "failed".into();
                        t.error = Some(error);
                    }
                    t.folder = installed.folder;
                }
                Err(error) => {
                    t.stage = "failed".into();
                    t.error = Some(error);
                }
            }
        }
    });
    Ok(())
}

/// `po engines strata install [version]`: installs Strata in Po's folder, in the foreground.
async fn install_strata_now(release: Option<&str>) -> Result<(), String> {
    let certified = crate::engines_survey::certified_release("strata").ok_or("no Strata release checked in this Po")?;
    let release = strata_release(&certified, release.map(str::to_owned)).await?;
    let plan = install::plan_strata(&certified.repo, &release).await?;
    println!("{}", t!("installs.planned", folder = format!("Strata {release} ({})", plan.build), size = mib(plan.bytes())));
    let last = std::sync::Mutex::new(None::<Stage>);
    let installed = install::install_strata(&certified.repo, &plan, &|stage, done, total| {
        let mut seen = last.lock().unwrap_or_else(|e| e.into_inner());
        if stage == Stage::Downloading {
            print!("\r  {} {} / {} Mo   ", stage_name(stage), mib(done), mib(total));
            let _ = std::io::Write::flush(&mut std::io::stdout());
        } else if *seen != Some(stage) {
            println!("\n  {}", stage_name(stage));
        }
        *seen = Some(stage);
    })
    .await?;
    println!("{}", t!("installs.strata.installed", folder = installed.folder, path = installed.path.display()));
    Ok(())
}

pub fn comfy_task() -> Option<po_wire::EngineTaskInfo> {
    COMFY_TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Installs ComfyUI in the background of the service; the Studio uses it once installed.
pub fn start_comfy_install() -> Result<(), String> {
    start_comfy_release(None)
}

/// Installs ComfyUI's `release` (its tag), or the latest stable one.
pub fn start_comfy_release(release: Option<String>) -> Result<(), String> {
    start_comfy_as(release, true)
}

/// [`start_comfy_release`]; `take_over`: the Studio then uses it (else it keeps the ComfyUI it uses).
fn start_comfy_as(release: Option<String>, take_over: bool) -> Result<(), String> {
    {
        let mut task = COMFY_TASK.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_some_and(|t| t.stage != "done" && t.stage != "failed") {
            return Err(t!("installs.busy").to_owned());
        }
        *task = Some(po_wire::EngineTaskInfo { kind: "comfyui".into(), stage: "downloading".into(), ..Default::default() });
    }
    tokio::spawn(async move {
        let outcome = async {
            let variant = install::comfy_variant(install::nvidia_driver());
            let plan = install::plan_comfy(release.as_deref(), variant).await?;
            if let Some(t) = COMFY_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                t.folder = format!("{} {}", plan.release, plan.backend);
                t.total_bytes = plan.bytes();
            }
            let installed = install::install_comfy(&plan, &|stage, done, total| {
                if let Some(t) = COMFY_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    t.stage = stage_key(stage).into();
                    t.done_bytes = done;
                    t.total_bytes = total;
                }
            })
            .await?;
            if take_over && let Some(paths) = install::comfy_paths(&installed.path) {
                crate::video::use_comfy(Some(paths))?;
            }
            Ok::<_, String>(installed)
        }
        .await;
        if let Some(t) = COMFY_TASK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            match outcome {
                Ok(installed) => {
                    t.stage = "done".into();
                    t.folder = installed.folder;
                }
                Err(error) => {
                    t.stage = "failed".into();
                    t.error = Some(error);
                }
            }
        }
    });
    Ok(())
}

/// The key of an engine in Po's checked releases, and the folder of Po's installs of it.
fn engine_keys(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "llama.cpp" => Some(("llama-cpp", install::LLAMA)),
        "strata" => Some(("strata", install::STRATA)),
        "comfyui" => Some(("comfyui", install::COMFY)),
        _ => None,
    }
}

/// `v1.1.0` and `1.1.0` are one release.
fn same_release(a: &str, b: &str) -> bool {
    a.trim_start_matches('v').eq_ignore_ascii_case(b.trim_start_matches('v'))
}

/// Every release of an engine its makers published, newest first, each with what Po knows of it:
/// the one it checked, the ones it installed, the one in use among them. llama.cpp publishes a
/// build a day: its last two hundred.
pub async fn releases(kind: &str) -> Result<Vec<po_wire::EngineRelease>, String> {
    let (key, folder) = engine_keys(kind).ok_or_else(|| t!("installs.not_this").to_owned())?;
    let certified = crate::engines_survey::certified_release(key).ok_or("no checked release in this Po")?;
    let pages = if kind == "llama.cpp" { 2 } else { 1 };
    let published = install::published_releases(&certified.repo, pages).await?;
    let installs = install::installs(folder);
    Ok(published
        .into_iter()
        .map(|r| {
            let mine = installs.iter().filter(|i| same_release(&i.receipt.release, &r.tag) || same_release(&i.receipt.build, &r.tag));
            po_wire::EngineRelease {
                checked: same_release(&r.tag, &certified.release),
                installed: mine.clone().next().is_some(),
                active: mine.into_iter().any(|i| i.active),
                tag: r.tag,
                date: r.date,
                prerelease: r.prerelease,
            }
        })
        .collect())
}

/// Installs this release exactly, in Po's folder (the user's own install never touched), and makes
/// it the one Po uses; followed as every install of the engine is.
pub fn start_release(kind: &str, release: String) -> Result<(), String> {
    let release = release.trim().to_owned();
    if release.is_empty() || release.contains(['/', '\\', ' ']) {
        return Err(t!("installs.not_this").to_owned());
    }
    match kind {
        "llama.cpp" => start(Which::Build(release)),
        "strata" => start_strata_install_then(Some(release), true),
        "comfyui" => start_comfy_release(Some(release)),
        _ => Err(t!("installs.not_this").to_owned()),
    }
}

/// The Strata Po installed is the one used (chosen by the user, and still there).
pub fn uses_po_strata() -> bool {
    po_local::prefs::LocalPrefs::load().engine("strata").source.as_deref() == Some("po") && install::active_strata().is_some()
}

/// The user's own Strata's folders (its install, its data): never Po's Strata's data folder.
fn user_strata_folders() -> Vec<std::path::PathBuf> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let detection = po_local::strata::detect(&crate::engines_ui::strata_choice(&prefs), &po_local::strata::Places::system());
    let mut out = Vec::new();
    if let Some(i) = detection.install.filter(|i| i.origin != po_local::strata::Origin::Po) {
        out.push(i.dir);
        out.extend(i.data_dir);
    }
    out.extend(dirs::data_local_dir().map(|d| d.join("Strata")));
    out
}

/// Downloads and prepares `size` of `family` with the Strata Po installed (Qwen4's tiers name their
/// family by themselves), then stops it: the model is then one of Po's.
async fn add_strata_model(size: &str, family: Option<&str>) -> Result<(), String> {
    let shown = std::sync::Mutex::new(0u64);
    let name = add_strata_model_with(size, family, &|done| {
        let mut last = shown.lock().unwrap_or_else(|e| e.into_inner());
        // Every 256 MB, on one line.
        if done >= *last + (256 << 20) {
            *last = done;
            print!("\r  {} {} Mo   ", stage_name(Stage::Downloading), done >> 20);
            let _ = std::io::Write::flush(&mut std::io::stdout());
        }
    })
    .await?;
    println!();
    println!("{}", t!("installs.strata.added", model = name));
    Ok(())
}

/// Downloads and prepares a model of the Strata Po installed (it starts it once, which fetches
/// and prepares it, then stops it): `progress` gets the bytes written in its data folder so far.
/// Returns the model's name in Po's list.
pub async fn add_strata_model_with(size: &str, family: Option<&str>, progress: &(dyn Fn(u64) + Send + Sync)) -> Result<String, String> {
    let program = install::active_strata().ok_or_else(|| t!("optimize.strata_needs_po").to_owned())?;
    let family = family.map(str::to_owned).or_else(|| {
        matches!(size.to_lowercase().as_str(), "compact" | "balanced" | "ultra").then(|| "qwen4-35b-a3b".to_owned())
    });
    let Some(family) = family else {
        return Err(t!("installs.strata.add_family").to_owned());
    };
    let data_dir = install::strata_data_dir();
    std::fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    // Never over a model served there (a session's, one kept by `po load`), another model loaded,
    // a game, or cards taken: the preparation loads the model.
    // A server left empty there (its model unloaded) is stopped first, its record with it.
    if !crate::engines_ui::free_idle_po_strata().await || crate::po_strata::read().is_some() {
        return Err(t!("installs.strata.add_busy").to_owned());
    }
    if !crate::running::loaded_with(&[]).await.is_empty() || po_local::prefs::LocalPrefs::load().game_mode {
        return Err(t!("optimize.unload_first").to_owned());
    }
    tracing::info!("{}", t!("installs.strata.adding", size = size, family = family.clone(), dir = data_dir.display()));
    let before = dir_bytes(&data_dir);
    let model = install::StrataModel::Own(po_local::strata::PoLaunch { family: family.clone(), size: size.to_owned(), data_dir: data_dir.clone() });
    let port = install::PO_STRATA_PORT;
    crate::po_strata::begin(size, crate::po_strata::LOADING);
    let launch = tokio::task::spawn_blocking({
        let program = program.clone();
        move || install::launch_strata(&program, &model, 32, port, &[])
    });
    tokio::pin!(launch);
    // What Strata writes in its data folder, measured every two seconds while it works.
    let launched = loop {
        tokio::select! {
            done = &mut launch => break done.map_err(|e| e.to_string())?,
            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {
                let dir = data_dir.clone();
                let now = tokio::task::spawn_blocking(move || dir_bytes(&dir)).await.unwrap_or(0);
                progress(now.saturating_sub(before));
            }
        }
    };
    // The port was free before: what serves there now is this command's own, stopped.
    if launched.is_ok() || !po_local::supervisor::port_is_free(port) {
        let _ = tokio::task::spawn_blocking(move || install::stop_strata(&program, port)).await;
    }
    crate::po_strata::clear_if_mine();
    launched?;
    let added = install::po_strata_configs().into_iter().find(|c| c.po_launch.as_ref().is_some_and(|l| l.size.eq_ignore_ascii_case(size) && l.family == family));
    Ok(added.map_or_else(|| size.to_owned(), |c| c.model_name))
}

/// The Stratas of this PC: the user's own (where Po found it) and the versions Po installed.
pub fn strata_versions(user_dir: Option<&std::path::Path>, user_version: Option<String>) -> Vec<po_wire::EngineVersionInfo> {
    let po = uses_po_strata();
    let mut out = Vec::new();
    if let Some(dir) = user_dir {
        out.push(po_wire::EngineVersionInfo { path: dir.display().to_string(), version: user_version, by_po: false, active: !po });
    }
    for i in install::installs(install::STRATA) {
        out.push(po_wire::EngineVersionInfo { path: i.path.display().to_string(), version: Some(i.receipt.release.clone()), by_po: true, active: po && i.active });
    }
    out
}

/// Uses this Strata: a version Po installed (made the one used) or the user's own.
/// The Strata release asked: the one checked with Po (none), the latest stable one (`latest`),
/// or a release by its number (`0.2.28`, `v0.2.28`).
async fn strata_release(certified: &crate::engines_survey::Certified, asked: Option<String>) -> Result<String, String> {
    match asked.as_deref().map(str::to_lowercase).as_deref() {
        None | Some("") => Ok(certified.release.clone()),
        Some("latest" | "derniere" | "dernière" | "last") => install::latest_tag(&certified.repo).await.map(|t| t.trim_start_matches('v').to_owned()),
        Some(other) => Ok(other.trim_start_matches('v').to_owned()),
    }
}

/// The installed Strata asked by its folder or its release (`0.2.27`).
fn strata_folder(asked: &str) -> Option<String> {
    let asked = asked.trim_start_matches('v');
    let installs = install::installs(install::STRATA);
    installs.iter().find(|i| i.folder == asked).or_else(|| installs.iter().find(|i| i.receipt.release == asked)).map(|i| i.folder.clone())
}

/// Makes a Strata Po installed (folder or release) the version of Po's Strata. Which Strata starts
/// the user's own models (theirs or Po's, `po engines strata use po|mine`) is left as they chose.
pub fn use_strata_version(asked: &str) -> Result<String, String> {
    let folder = strata_folder(asked).ok_or_else(|| t!("installs.not_installed", version = asked).to_owned())?;
    install::use_version(install::STRATA, &folder)?;
    Ok(t!("installs.now_used", folder = folder).to_owned())
}

/// Makes a Strata Po installed the one Po starts, for every model: its version in Po's folder and
/// Po's Strata rather than the user's own (never changed, one touch to go back to it).
pub fn use_po_strata(asked: &str) -> Result<String, String> {
    let folder = strata_folder(asked).ok_or_else(|| t!("installs.not_installed", version = asked).to_owned())?;
    install::use_version(install::STRATA, &folder)?;
    let mut prefs = po_local::prefs::LocalPrefs::load();
    prefs.engine_mut("strata").source = Some("po".into());
    prefs.save().map_err(|e| e.to_string())?;
    Ok(t!("installs.now_used", folder = folder).to_owned())
}

pub fn select_strata(path: &str) -> Result<String, String> {
    let dir = std::path::Path::new(path);
    let mut prefs = po_local::prefs::LocalPrefs::load();
    if dir.starts_with(install::root()) {
        let folder = dir.file_name().map(|f| f.to_string_lossy().into_owned()).ok_or("not one of Po's versions")?;
        install::use_version(install::STRATA, &folder)?;
        prefs.engine_mut("strata").source = Some("po".into());
    } else {
        prefs.engine_mut("strata").source = None;
    }
    prefs.save().map_err(|e| e.to_string())?;
    Ok(t!("installs.select.done", path = path).to_owned())
}

/// Every llama.cpp of this PC with its version, the one used marked (`--version` asked of each,
/// a few seconds at most).
pub fn llama_versions() -> Vec<po_wire::EngineVersionInfo> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let choice = po_local::llama::Choice::from_prefs(&prefs);
    let env = po_local::llama::Env { wsl: false, ..po_local::llama::Env::system(&prefs) };
    let candidates = po_local::llama::candidates(&choice, &env);
    let root = install::root();
    candidates
        .iter()
        .enumerate()
        .map(|(i, l)| po_wire::EngineVersionInfo {
            path: l.path.display().to_string(),
            version: po_local::llama::version(&l.path, std::time::Duration::from_secs(5)),
            by_po: l.path.starts_with(&root),
            // The first is the one detection picks: the one Po starts.
            active: i == 0,
        })
        .collect()
}

/// Uses this llama.cpp: a version Po installed (made the one used, Po's own before the PC's), or
/// one of the user's (its file kept, Po's own no longer first). Nothing else changes.
pub fn select_llama(path: &str) -> Result<String, String> {
    let file = std::path::Path::new(path);
    if !file.is_file() {
        return Err(t!("installs.select.missing", path = path).to_owned());
    }
    let mut prefs = po_local::prefs::LocalPrefs::load();
    let root = install::root();
    if file.starts_with(&root) {
        // `…\engines\llama.cpp\<folder>in\llama-server.exe`
        let folder = file.parent().and_then(|bin| bin.parent()).and_then(|f| f.file_name()).map(|f| f.to_string_lossy().into_owned()).ok_or("not one of Po's versions")?;
        install::use_version(LLAMA, &folder)?;
        prefs.engine_mut(po_local::prefs::LLAMA_CPP).source = Some("po".into());
    } else {
        let engine = prefs.engine_mut(po_local::prefs::LLAMA_CPP);
        engine.executable = Some(path.to_owned());
        engine.source = None;
        prefs.llama_server = Some(path.to_owned());
    }
    prefs.save().map_err(|e| e.to_string())?;
    Ok(t!("installs.select.done", path = path).to_owned())
}

/// Turns the following of Po's recommended version on or off for an engine (`llama.cpp`,
/// `comfyui`); what is said back.
pub fn set_auto_update(kind: &str, on: bool) -> Result<String, String> {
    let key = prefs_key(kind).ok_or_else(|| t!("installs.auto.unknown", kind = kind).to_owned())?;
    let mut prefs = po_local::prefs::LocalPrefs::load();
    prefs.engine_mut(key).auto_update = if on { None } else { Some(false) };
    prefs.save().map_err(|e| e.to_string())?;
    Ok(if on { t!("installs.auto.on").to_owned() } else { t!("installs.auto.off").to_owned() })
}

/// The settings key of an engine Po installs.
fn prefs_key(kind: &str) -> Option<&'static str> {
    match kind.to_lowercase().as_str() {
        "llama.cpp" | "llama" | "llama-cpp" => Some(po_local::prefs::LLAMA_CPP),
        "comfyui" | "comfy" => Some(install::COMFY),
        _ => None,
    }
}

/// Whether Po's install of `kind` follows Po's recommended version.
pub fn auto_update(kind: &str) -> bool {
    prefs_key(kind).is_some_and(|key| po_local::prefs::LocalPrefs::load().engine(key).auto_update())
}

/// What to install so that Po's own install of an engine is at the recommended version: its
/// release, when Po installed that engine, follows its recommendation, and is older. An engine
/// Po never installed gets nothing - nothing is installed that the user did not choose - and a
/// newer version (a build chosen on purpose, for a model the recommended one does not run) is
/// never replaced: b12973, taken for Qwen4, was put back to v1.1.0 (2026-12-04).
fn behind(engine: &str, certified: &str, matches: &str, follows: bool) -> Option<String> {
    let active = install::installs(engine).into_iter().find(|i| i.active)?;
    if !follows || active.receipt.release == certified {
        return None;
    }
    let newer_or_same = match (build_number(&active.receipt.build), build_number(matches)) {
        (Some(have), Some(want)) => have >= want,
        _ => match (release_number(&active.receipt.release), release_number(certified)) {
            (Some(have), Some(want)) => have >= want,
            _ => false,
        },
    };
    (!newer_or_same).then(|| certified.to_owned())
}

/// `b12973` or `build 12774` → 12973, 12774.
fn build_number(text: &str) -> Option<u64> {
    let digits = text.trim().strip_prefix("build ").or_else(|| text.trim().strip_prefix('b'))?;
    digits.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// `v0.47.0` → (0, 47, 0).
fn release_number(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// Brings Po's own installs to the versions this Po recommends (see [`behind`]), in the
/// background; the version before stays, one step back. What was started.
pub fn keep_recommended() -> Vec<String> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let mut started = Vec::new();
    if let Some(certified) = crate::engines_survey::certified_release("llama-cpp")
        && let Some(release) = behind(LLAMA, &certified.release, &certified.matches, prefs.engine(po_local::prefs::LLAMA_CPP).auto_update())
        && start_as(Which::Checked, false).is_ok()
    {
        started.push(format!("llama.cpp {release}"));
    }
    if let Some(certified) = crate::engines_survey::certified_release("comfyui")
        && let Some(release) = behind(install::COMFY, &certified.release, &certified.matches, prefs.engine(install::COMFY).auto_update())
    {
        // The Studio goes on with the ComfyUI it uses: Po's, updated, or the user's own.
        let uses_po = crate::video::load_config().is_some_and(|c| std::path::Path::new(&c.comfy_dir).starts_with(install::root()));
        if start_comfy_as(Some(release.clone()), uses_po).is_ok() {
            started.push(format!("ComfyUI {release}"));
        }
    }
    started
}

#[cfg(test)]
mod auto_update_tests {
    /// Only what Po installed follows its recommendation, and only when the user lets it.
    #[test]
    fn only_pos_own_install_follows_the_recommended_version() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests that touch PO_ENGINES_DIR / PO_LOCAL_PREFS hold PREFS_ENV.
        unsafe {
            std::env::set_var("PO_ENGINES_DIR", dir.path());
            std::env::set_var("PO_LOCAL_PREFS", dir.path().join("local.json"));
        }
        assert_eq!(super::behind("llama.cpp", "v1.1.0", "build 12774", true), None, "never installed by Po: nothing");
        let version = dir.path().join("llama.cpp").join("v1.0.0-b1-cpu");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("receipt.json"), r#"{"release":"v1.0.0","build":"b1","backend":"cpu","assets":[],"installed_at":"","po":""}"#).unwrap();
        std::fs::write(dir.path().join("llama.cpp").join("state.json"), r#"{"active":"v1.0.0-b1-cpu"}"#).unwrap();
        assert_eq!(super::behind("llama.cpp", "v1.1.0", "build 12774", true), Some("v1.1.0".into()));
        assert_eq!(super::behind("llama.cpp", "v1.0.0", "build 1", true), None, "already at it");
        assert_eq!(super::behind("llama.cpp", "v1.1.0", "build 12774", false), None, "turned off");
        // A build newer than the recommended release, chosen on purpose, stays.
        let newer = dir.path().join("llama.cpp").join("b12973-cuda");
        std::fs::create_dir_all(&newer).unwrap();
        std::fs::write(newer.join("receipt.json"), r#"{"release":"b12973","build":"b12973","backend":"cuda","assets":[],"installed_at":"","po":""}"#).unwrap();
        std::fs::write(dir.path().join("llama.cpp").join("state.json"), r#"{"active":"b12973-cuda"}"#).unwrap();
        assert_eq!(super::behind("llama.cpp", "v1.1.0", "build 12774", true), None, "never back to an older one");
        assert_eq!(super::behind("llama.cpp", "v1.2.0", "build 13500", true), Some("v1.2.0".into()), "forward only");
        assert!(super::auto_update("llama.cpp"), "on by default");
        super::set_auto_update("llama.cpp", false).unwrap();
        assert!(!super::auto_update("llama.cpp"));
        super::set_auto_update("llama.cpp", true).unwrap();
        assert!(super::auto_update("llama.cpp"));
        unsafe { std::env::remove_var("PO_ENGINES_DIR") };
    }
}

#[cfg(test)]
mod releases_online {
    /// On GitHub (network): every engine's releases, the one Po checked among them.
    #[tokio::test]
    #[ignore]
    async fn each_engine_lists_its_releases() {
        for kind in ["llama.cpp", "strata", "comfyui"] {
            let list = super::releases(kind).await.unwrap();
            eprintln!("{kind}: {} releases, first {:?}, checked {:?}", list.len(), list.first(), list.iter().find(|r| r.checked).map(|r| &r.tag));
            assert!(!list.is_empty() && list.iter().all(|r| !r.tag.is_empty()));
        }
        assert!(super::start_release("llama.cpp", "../x".into()).is_err());
    }
}

#[cfg(test)]
mod hf_search {
    use std::path::Path;

    /// A file found online is the one on the PC only from the same publisher, or one unsaid.
    #[test]
    fn the_same_file_is_the_same_name_from_the_same_publisher() {
        let name = "Qwen3-8B-Q4_K_M.gguf";
        assert!(super::same_file(Path::new("D:/models/Qwen3-8B-Q4_K_M.gguf"), "unsloth/Qwen3-8B-GGUF", name));
        assert!(super::same_file(Path::new("D:/models/unsloth/Qwen3-8B-Q4_K_M.gguf"), "unsloth/Qwen3-8B-GGUF", name));
        assert!(!super::same_file(Path::new("D:/models/bartowski/Qwen3-8B-Q4_K_M.gguf"), "unsloth/Qwen3-8B-GGUF", name));
        assert!(!super::same_file(Path::new("D:/models/Qwen3-8B-Q8_0.gguf"), "unsloth/Qwen3-8B-GGUF", name));
    }

    /// On Hugging Face (network): GGUF models of a query, each with its size and fit.
    #[tokio::test]
    #[ignore]
    async fn gguf_models_are_found() {
        let found = super::search_models("qwen3.5 2b").await.unwrap();
        for f in &found {
            eprintln!("  {:<40} {:<45} {:>6} MiB {}", f.repo, f.file, f.bytes >> 20, f.fit);
        }
        assert!(found.iter().any(|f| f.file.to_lowercase().ends_with(".gguf") && f.bytes > 0));
        assert!(super::search_models("q").await.is_err(), "too short");
    }
}
