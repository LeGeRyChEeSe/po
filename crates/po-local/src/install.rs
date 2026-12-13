//! Engines Po installs itself, in a folder of its own: `%LOCALAPPDATA%\po\engines\<engine>\<version>`.
//! Nothing outside it changes - no `PATH`, no registry, no service. Each version keeps its own
//! folder; `state.json` says which one is used and which was used before, to go back in one step.
//!
//! An install is downloaded into a staging folder, each archive checked against its SHA-256 (the
//! one pinned in Po for the version it checked, else the one GitHub publishes for the file), unpacked
//! safely, tried (`--version` must name the expected build, `--list-devices` must see the cards a
//! CUDA build is for), and only then put in place and made the one used.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest;

/// Where Po's own engines live (`PO_ENGINES_DIR` for tests).
pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("PO_ENGINES_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("po").join("engines")
}

/// The engine folder names under [`root`].
pub const LLAMA: &str = "llama.cpp";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    /// The version folder in use.
    pub active: Option<String>,
    /// The ones used before, the latest first (one step back is `previous[0]`).
    #[serde(default)]
    pub previous: Vec<String>,
}

/// What an installed version is, written beside it when it was installed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    /// `v1.1.0` (a stable release) or the build tag when installed from one.
    pub release: String,
    /// `b12774`.
    pub build: String,
    /// `cuda-13.5`, `cuda-12.4`, `vulkan`, `cpu`.
    pub backend: String,
    /// The archives and their SHA-256.
    pub assets: Vec<(String, String)>,
    pub installed_at: String,
    /// The version of Po that installed it.
    pub po: String,
}

/// An installed version, as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub folder: String,
    pub path: PathBuf,
    pub receipt: Receipt,
    pub active: bool,
    pub bytes: u64,
}

fn engine_dir(engine: &str) -> PathBuf {
    root().join(engine)
}

pub fn state(engine: &str) -> State {
    std::fs::read_to_string(engine_dir(engine).join("state.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_state(engine: &str, state: &State) -> std::io::Result<()> {
    let dir = engine_dir(engine);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("state.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(state).map_err(std::io::Error::other)?)?;
    // Replaced in one step: a crash leaves the old state or the new one, never half of one.
    std::fs::rename(&tmp, dir.join("state.json"))
}

fn folder_size(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .map(|entries| {
            entries.flatten().map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => folder_size(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            }).sum()
        })
        .unwrap_or(0)
}

/// A version's size, measured once and kept beside its receipt: a ComfyUI holds more than a
/// hundred thousand files. Measured again in the background after a day.
fn known_size(path: &Path) -> u64 {
    const A_DAY: std::time::Duration = std::time::Duration::from_secs(86_400);
    let kept = path.join(".po-size");
    let measure = |path: &Path| {
        let bytes = folder_size(path);
        let _ = std::fs::write(path.join(".po-size"), bytes.to_string());
        bytes
    };
    let Some(bytes) = std::fs::read_to_string(&kept).ok().and_then(|t| t.trim().parse::<u64>().ok()) else { return measure(path) };
    let old = kept.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > A_DAY);
    if old {
        // Dated now: one measure at a time, whoever asks meanwhile.
        let _ = std::fs::write(&kept, bytes.to_string());
        let path = path.to_owned();
        std::thread::spawn(move || measure(&path));
    }
    bytes
}

/// The versions installed, the one used first.
pub fn installs(engine: &str) -> Vec<Install> {
    let state = state(engine);
    let Ok(entries) = std::fs::read_dir(engine_dir(engine)) else { return Vec::new() };
    let mut out: Vec<Install> = entries
        .flatten()
        .filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let receipt = std::fs::read_to_string(e.path().join("receipt.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
            let folder = e.file_name().to_string_lossy().into_owned();
            Some(Install { active: state.active.as_deref() == Some(folder.as_str()), bytes: known_size(&e.path()), path: e.path(), folder, receipt })
        })
        .collect();
    out.sort_by(|a, b| b.active.cmp(&a.active).then(b.folder.cmp(&a.folder)));
    out
}

/// The program of the version in use (`llama-server.exe`), when Po installed one.
pub fn active_server(engine: &str) -> Option<PathBuf> {
    let active = state(engine).active?;
    let exe = engine_dir(engine).join(active).join("bin").join(server_exe());
    exe.is_file().then_some(exe)
}

fn server_exe() -> &'static str {
    if cfg!(windows) { "llama-server.exe" } else { "llama-server" }
}

/// Makes an installed version the one used; the one used until now becomes the step back.
pub fn use_version(engine: &str, folder: &str) -> Result<(), String> {
    if !engine_dir(engine).join(folder).join("receipt.json").is_file() {
        return Err(format!("{folder}: not installed"));
    }
    let mut state = state(engine);
    if state.active.as_deref() == Some(folder) {
        return Ok(());
    }
    if let Some(old) = state.active.take() {
        state.previous.retain(|p| p != &old && p != folder);
        state.previous.insert(0, old);
    }
    state.previous.retain(|p| p != folder);
    state.active = Some(folder.to_owned());
    save_state(engine, &state).map_err(|e| e.to_string())
}

/// Goes back to the version used before.
pub fn rollback(engine: &str) -> Result<String, String> {
    let previous = state(engine).previous.into_iter().find(|p| engine_dir(engine).join(p).join("receipt.json").is_file()).ok_or("no previous version")?;
    use_version(engine, &previous)?;
    Ok(previous)
}

/// Removes an installed version; the one in use is refused.
pub fn remove(engine: &str, folder: &str) -> Result<(), String> {
    if state(engine).active.as_deref() == Some(folder) {
        return Err(format!("{folder} is the version in use"));
    }
    let path = engine_dir(engine).join(folder);
    if !path.join("receipt.json").is_file() {
        return Err(format!("{folder}: not installed"));
    }
    std::fs::remove_dir_all(&path).map_err(|e| format!("{folder}: {e} (still running?)"))?;
    let mut state = state(engine);
    state.previous.retain(|p| p != folder);
    save_state(engine, &state).map_err(|e| e.to_string())
}

// ---- What to install ----

/// A file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Hex SHA-256 it must have.
    pub sha256: String,
}

/// A version to install, its files chosen for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub release: String,
    pub build: String,
    pub backend: String,
    pub assets: Vec<Asset>,
}

impl Plan {
    /// `v1.1.0-b12774-cuda-13.5`; a build installed by its own tag is named once (`b12973-cuda-13.5`).
    pub fn folder(&self) -> String {
        if self.release == self.build {
            format!("{}-{}", self.build, self.backend)
        } else {
            format!("{}-{}-{}", self.release, self.build, self.backend)
        }
    }

    pub fn bytes(&self) -> u64 {
        self.assets.iter().map(|a| a.size).sum()
    }
}

/// The build for this machine's cards: CUDA 13 with a recent driver (580 and up), CUDA 12.4
/// with an older one, Vulkan for other cards, else the processor.
pub fn backend_for(nvidia_driver: Option<f32>, other_gpu: bool) -> &'static str {
    match nvidia_driver {
        Some(driver) if driver >= 580.0 => "cuda-13.5",
        Some(driver) if driver >= 528.0 => "cuda-12.4",
        Some(_) => "vulkan",
        None if other_gpu => "vulkan",
        None => "cpu",
    }
}

/// The NVIDIA driver version (`621.40` → 621.4), when there is one.
pub fn nvidia_driver() -> Option<f32> {
    let mut command = std::process::Command::new("nvidia-smi");
    command.args(["--query-gpu=driver_version", "--format=csv,noheader"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    String::from_utf8_lossy(&output.stdout).lines().next()?.trim().parse().ok()
}

/// The names of a build's Windows archives for a backend: the server, and the CUDA runtime it
/// needs beside it.
pub fn asset_names(build: &str, backend: &str) -> Vec<String> {
    let mut names = vec![format!("llama-{build}-bin-win-{backend}-x64.zip")];
    if backend.starts_with("cuda") {
        names.push(format!("cudart-llama-bin-win-{backend}-x64.zip"));
    }
    names
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
}

/// One release a repository published: its tag, its day (`2026-12-01`), whether its makers call
/// it a pre-release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedRelease {
    pub tag: String,
    pub date: String,
    pub prerelease: bool,
}

/// The releases `repo` published, newest first (`pages` of a hundred at most).
pub async fn published_releases(repo: &str, pages: u32) -> Result<Vec<PublishedRelease>, String> {
    let mut out = Vec::new();
    for page in 1..=pages.max(1) {
        let url = format!("https://api.github.com/repos/{repo}/releases?per_page=100&page={page}");
        let response = client().get(&url).send().await.map_err(|e| format!("GitHub: {e}"))?;
        if !response.status().is_success() {
            if out.is_empty() {
                return Err(format!("GitHub: {}", response.status()));
            }
            break;
        }
        let list: Vec<GhRelease> = response.json().await.map_err(|e| format!("GitHub: {e}"))?;
        let last = list.len() < 100;
        out.extend(list.into_iter().map(|r| PublishedRelease {
            date: r.published_at.as_deref().map(|d| d.chars().take(10).collect()).unwrap_or_default(),
            prerelease: r.prerelease,
            tag: r.tag_name,
        }));
        if last {
            break;
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("po/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(3600))
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

async fn release(repo: &str, which: &str) -> Result<GhRelease, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/{which}");
    let response = client().get(&url).send().await.map_err(|e| format!("GitHub: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("GitHub: {} for {which}", response.status()));
    }
    response.json().await.map_err(|e| format!("GitHub: {e}"))
}

/// The newest release published, nightlies and pre-releases included (llama.cpp's `b13007`).
pub async fn newest_tag(repo: &str) -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=1");
    let response = client().get(&url).send().await.map_err(|e| format!("GitHub: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("GitHub: {}", response.status()));
    }
    let list: Vec<GhRelease> = response.json().await.map_err(|e| format!("GitHub: {e}"))?;
    list.into_iter().next().map(|r| r.tag_name).ok_or_else(|| format!("{repo}: no release"))
}

/// The latest stable release's tag (pre-releases and nightlies skipped).
pub async fn latest_tag(repo: &str) -> Result<String, String> {
    release(repo, "latest").await.map(|r| r.tag_name)
}

/// The llama.cpp build a stable release points at: its only asset, `nightly-tag.txt`, names it.
async fn build_of_stable(repo: &str, stable: &GhRelease) -> Result<String, String> {
    let pointer = stable.assets.iter().find(|a| a.name == "nightly-tag.txt").ok_or("the stable release names no build")?;
    let text = client().get(&pointer.browser_download_url).send().await.map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    let build = text.trim().to_owned();
    if !build.starts_with('b') || !build[1..].chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("{repo}: unexpected build name {build:?}"));
    }
    Ok(build)
}

/// A llama.cpp build's tag (`b12973`), as opposed to a stable release's (`v1.1.0`).
pub fn is_build_tag(tag: &str) -> bool {
    tag.len() > 1 && tag.starts_with('b') && tag[1..].chars().all(|c| c.is_ascii_digit())
}

/// Plans a llama.cpp install: `release` a stable release (`v1.1.0`), a build (`b12973`: a model
/// newer than the stable release, tried on purpose), or `None` for the latest stable one.
/// `pins` are SHA-256 Po checked itself, by file name: they win over GitHub's.
pub async fn plan_llama(repo: &str, release_tag: Option<&str>, backend: &str, pins: &[(String, String)]) -> Result<Plan, String> {
    if let Some(build) = release_tag.filter(|t| is_build_tag(t)) {
        return plan_build(repo, build, build, backend, pins).await;
    }
    let stable = release(repo, &release_tag.map_or("latest".into(), |t| format!("tags/{t}"))).await?;
    let build = build_of_stable(repo, &stable).await?;
    plan_build(repo, &stable.tag_name, &build, backend, pins).await
}

/// The files of `build` for `backend`, each with the checksum it is checked against.
async fn plan_build(repo: &str, release_name: &str, build: &str, backend: &str, pins: &[(String, String)]) -> Result<Plan, String> {
    let build = build.to_owned();
    let files = release(repo, &format!("tags/{build}")).await?;
    let mut assets = Vec::new();
    for name in asset_names(&build, backend) {
        let found = files.assets.iter().find(|a| a.name == name).ok_or_else(|| format!("{build}: no file {name}"))?;
        let published = found.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_owned);
        let pinned = pins.iter().find(|(n, _)| *n == name).map(|(_, h)| h.clone());
        if let (Some(pin), Some(published)) = (&pinned, &published)
            && !pin.eq_ignore_ascii_case(published)
        {
            return Err(format!("{name}: GitHub's checksum differs from the one Po checked - refused"));
        }
        let sha256 = pinned.or(published).ok_or_else(|| format!("{name}: no checksum to verify it against - refused"))?;
        assets.push(Asset { name, url: found.browser_download_url.clone(), size: found.size, sha256: sha256.to_lowercase() });
    }
    Ok(Plan { release: release_name.to_owned(), build, backend: backend.to_owned(), assets })
}

// ---- Installing ----

/// Where an install stands, for the screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Downloading,
    Verifying,
    Extracting,
    Testing,
    Activating,
    Done,
}

/// One install of an engine at a time, whichever Po asks (the service, a terminal).
struct Lock(std::fs::File);

impl Lock {
    fn take(engine: &str) -> Result<Self, String> {
        let dir = engine_dir(engine);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")).map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(_) => Err(format!("{engine}: another install is running")),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Downloads `asset` into `dir`, its SHA-256 computed on the way; a wrong one is refused and the
/// file removed.
async fn download(asset: &Asset, dir: &Path, done: &mut u64, total: u64, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync)) -> Result<PathBuf, String> {
    use futures_util::StreamExt;
    use std::io::Write;
    let path = dir.join(&asset.name);
    let response = client().get(&asset.url).send().await.map_err(|e| format!("{}: {e}", asset.name))?;
    if !response.status().is_success() {
        return Err(format!("{}: {}", asset.name, response.status()));
    }
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut hasher = sha2::Sha256::new();
    let mut stream = response.bytes_stream();
    let mut last = std::time::Instant::now();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{}: {e}", asset.name))?;
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        *done += chunk.len() as u64;
        if last.elapsed() > std::time::Duration::from_millis(400) {
            progress(Stage::Downloading, *done, total);
            last = std::time::Instant::now();
        }
    }
    drop(file);
    progress(Stage::Verifying, *done, total);
    let got = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if got != asset.sha256 {
        let _ = std::fs::remove_file(&path);
        return Err(format!("{}: checksum {got} is not the expected {} - the file was removed", asset.name, asset.sha256));
    }
    Ok(path)
}

/// Unpacks a zip into `into`, refusing any entry that would land outside it.
pub fn unzip(archive: &Path, into: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", archive.display()))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("{}: an entry leads outside the folder ({:?}) - refused", archive.display(), entry.name()));
        };
        let target = into.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Runs the installed server with `args`; what it printed.
fn try_server(exe: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = std::process::Command::new(exe);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok(format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

// ---- Strata ----

/// Strata's folder under [`root`].
pub const STRATA: &str = "strata";

/// Where a Strata Po installed keeps its engine, its drafter and its settings (`STRATA_DATA_DIR`):
/// its own, never the user's `%LOCALAPPDATA%\Strata` nor their own install.
pub fn strata_data_dir() -> PathBuf {
    // Tests: their own folder, never the user's (whose prefs may name one on their disk).
    if let Some(dir) = std::env::var_os("PO_STRATA_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    // Chosen by the user (a disk with room: a model and its prepared files take tens of GB).
    crate::prefs::LocalPrefs::load().engine("strata").po_data_dir.clone().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| engine_dir(STRATA).join("data"))
}

/// Where the Strata Po installed writes its launch records (`<size>-<context>.json`, `.choices.json`).
fn strata_launch_dir() -> PathBuf {
    engine_dir(STRATA).join("home").join("Local").join("Strata").join("launch")
}

/// The models the Strata Po installed downloaded and prepared itself, read from its launch records:
/// those it started from its own download (no `model_path`), with their files.
pub fn po_strata_configs() -> Vec<crate::strata::RunConfig> {
    // Only the Strata Po installed starts them: without it, they are not models to offer.
    if active_strata().is_none() {
        return Vec::new();
    }
    let Ok(dir) = std::fs::read_dir(strata_launch_dir()) else { return Vec::new() };
    let mut out: Vec<crate::strata::RunConfig> = Vec::new();
    for entry in dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(tag) = name.strip_suffix(".choices.json") else { continue };
        let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let (Some(choices), Some(run)) = (read(&entry.path()), read(&strata_launch_dir().join(format!("{tag}.json")))) else { continue };
        // The user's own files (through Po's junction): their config lists them already.
        if choices["model_path"].as_str().is_some_and(|p| !p.is_empty()) {
            continue;
        }
        let (Some(family), Some(size), Some(model_name)) = (choices["family"].as_str(), choices["model"].as_str(), run["model_name"].as_str()) else { continue };
        let data_dir = choices["data_dir"].as_str().map(PathBuf::from).unwrap_or_else(strata_data_dir);
        // Its files: the paths among the engine's arguments.
        let args: Vec<String> = run["args"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        let files: Vec<PathBuf> = args.iter().map(PathBuf::from).filter(|p| p.extension().is_some() && p.is_absolute()).collect();
        let missing: Vec<PathBuf> = files.iter().filter(|f| !f.is_file()).cloned().collect();
        let sizes: Vec<u64> = files.iter().map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
        if out.iter().any(|c| c.model_name == model_name) {
            continue;
        }
        out.push(crate::strata::RunConfig {
            path: entry.path(),
            tag: tag.to_owned(),
            model_name: model_name.to_owned(),
            port: PO_STRATA_PORT,
            model_files: files,
            missing,
            shard1_bytes: sizes.iter().copied().max().unwrap_or(0),
            size_bytes: sizes.iter().sum(),
            quant: Some(size.to_owned()),
            gpus: choices["gpus"].as_array().map(|g| g.iter().filter_map(|v| v.as_u64()).filter_map(|v| u32::try_from(v).ok()).collect()).unwrap_or_default(),
            engine_exe: None,
            mtp: false,
            variant: None,
            po_launch: Some(crate::strata::PoLaunch { family: family.to_owned(), size: size.to_owned(), data_dir }),
        });
    }
    out.sort_by(|a, b| a.model_name.cmp(&b.model_name));
    out
}

/// What the Strata Po installed starts: the user's files (seen through Po's folder), or a model
/// it prepared itself.
#[derive(Debug, Clone)]
pub enum StrataModel {
    /// The user's model folder, the size Strata knows it by, and the expert profile their own
    /// Strata learned for it (`--expert-profile-save` of their config), if it learns one.
    Files { dir: PathBuf, size: String, learned: Option<PathBuf> },
    /// Downloaded and prepared by it: its family, size and data folder.
    Own(crate::strata::PoLaunch),
}

impl StrataModel {
    pub fn of(config: &crate::strata::RunConfig) -> Option<Self> {
        if let Some(own) = &config.po_launch {
            return Some(Self::Own(own.clone()));
        }
        let dir = config.model_files.first().and_then(|f| f.parent())?.to_path_buf();
        let size = config.quant.clone().unwrap_or_else(|| config.model_name.rsplit('-').next().unwrap_or_default().to_owned()).to_lowercase();
        let learned = std::fs::read_to_string(&config.path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| {
                let args: Vec<String> = v["args"].as_array()?.iter().filter_map(|a| a.as_str().map(str::to_owned)).collect();
                let at = args.iter().position(|a| a == "--expert-profile-save")?;
                args.get(at + 1).map(PathBuf::from)
            })
            .filter(|p| p.is_file());
        Some(Self::Files { dir, size, learned })
    }

    /// The name its learned expert profile is kept under: the size, after the family if any.
    fn profile_key(&self) -> String {
        match self {
            Self::Files { size, .. } => size.to_lowercase(),
            Self::Own(own) => format!("{}-{}", own.family, own.size).to_lowercase(),
        }
    }
}

/// The picture reader of the user's model (`mmproj*.gguf` in its folder or the one above, as
/// Strata's own data folder keeps it), if they have one.
pub fn user_picture_reader(model: &StrataModel) -> Option<PathBuf> {
    let StrataModel::Files { dir, .. } = model else { return None };
    let found = |d: &Path| -> Option<PathBuf> {
        let mut readers: Vec<PathBuf> = std::fs::read_dir(d)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.file_name().is_some_and(|n| { let n = n.to_string_lossy().to_lowercase(); n.starts_with("mmproj") && n.ends_with(".gguf") }))
            .collect();
        readers.sort();
        readers.into_iter().next()
    };
    found(dir).or_else(|| dir.parent().and_then(found))
}

/// Where the pictures of a model of the Strata Po installed are read, written into its installed
/// run config (`install/strata-<model>.json`) the way the user's own Strata did it by hand:
/// `vision.cuda_device` puts the reader alone on a card the model does not use (the server's own
/// setting, #408; the 3070 Ti beside a model on the 4070 SUPER, 2026-10-13), and `vision.mmproj`
/// names the user's picture file, read where it is. Strata's setup rebuilds that section at every
/// start but carries over the keys it does not write and a picture file of the user's own
/// (`carry_over`): what is written here stays. `card` None: the reader where Strata puts it (an
/// earlier card taken out). Returns whether the file changed.
///
/// The launcher skips Strata's setup when the section already says the picture place asked for
/// (no `"gpu": true` reads as the processor): a section without its reader (`exe`) then started
/// the server on half a section (`KeyError: 'exe'`, 2026-12-08). Such a section is marked with the
/// other place, so the setup runs and writes it whole, keeping what Po put there.
pub fn place_picture_reader(config: &Path, reader: Option<&Path>, card: Option<u32>, mode: &str) -> Result<bool, String> {
    let text = std::fs::read_to_string(config).map_err(|e| e.to_string())?;
    let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let object = value.as_object_mut().ok_or("not a JSON object")?;
    let mut vision = object.get("vision").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let before = vision.clone();
    match card {
        Some(card) => {
            vision.insert("cuda_device".into(), serde_json::Value::from(card));
        }
        None => {
            vision.remove("cuda_device");
        }
    }
    if let Some(reader) = reader {
        vision.insert("mmproj".into(), serde_json::Value::String(reader.display().to_string()));
    }
    if !vision.is_empty() && !vision.contains_key("exe") {
        match mode {
            "gpu" | "cpu" => {
                vision.insert("gpu".into(), serde_json::Value::Bool(mode == "cpu"));
            }
            // "on": Strata's choice, never compared with the section: without one, its setup runs.
            _ => vision.clear(),
        }
    }
    if vision == before {
        return Ok(false);
    }
    if vision.is_empty() {
        object.remove("vision");
    } else {
        object.insert("vision".into(), serde_json::Value::Object(vision));
    }
    let fresh = config.with_extension("json.po-new");
    std::fs::write(&fresh, serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&fresh, config).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Pictures off: a vision section holding only what Po wrote there ([`place_picture_reader`]) is
/// taken out, so that no start reads half a section. One Strata's setup wrote is left as it is.
pub fn clear_picture_reader(config: &Path) -> Result<bool, String> {
    let text = std::fs::read_to_string(config).map_err(|e| e.to_string())?;
    let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let object = value.as_object_mut().ok_or("not a JSON object")?;
    let only_po = object.get("vision").and_then(|v| v.as_object()).is_some_and(|v| !v.contains_key("exe"));
    if !only_po {
        return Ok(false);
    }
    object.remove("vision");
    let fresh = config.with_extension("json.po-new");
    std::fs::write(&fresh, serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&fresh, config).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The installed run config of a model of the Strata Po installed, if it has one.
fn installed_config(model: &StrataModel) -> Option<PathBuf> {
    Some(engine_dir(STRATA).join("install").join(format!("strata-{}.json", model.profile_key()))).filter(|p| p.is_file())
}

/// The cards the installed run config of a model puts its engine on (`"gpu"`: a number or a list).
pub fn strata_engine_cards(model: &StrataModel) -> Vec<u32> {
    let Some(value) = installed_config(model).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        return Vec::new();
    };
    match &value["gpu"] {
        serde_json::Value::Array(list) => list.iter().filter_map(|v| v.as_u64()).filter_map(|v| u32::try_from(v).ok()).collect(),
        v => v.as_u64().and_then(|v| u32::try_from(v).ok()).into_iter().collect(),
    }
}

/// `--vision-card N` (Po's own, never given to Strata) taken out of kept flags: the card asked for
/// the pictures, and the flags left, with `--vision gpu` when it is there.
/// Strata's launcher keeps the drafter a launch named for the next ones (its launch config's
/// "drafting"): an optimization's MTP try left Qwen3.8 on MTP instead of the drafter Strata picks
/// (2026-12-08). Always named, then: the one kept, else Strata's own choice (`auto`).
fn with_named_drafter(mut extra: Vec<String>) -> Vec<String> {
    if !extra.iter().any(|e| e == "--drafting") {
        extra.extend(["--drafting".to_owned(), "auto".to_owned()]);
    }
    extra
}

fn take_vision_card(extra: &[String]) -> (Option<u32>, Vec<String>) {
    let mut out = Vec::new();
    let mut card = None;
    let mut words = extra.iter();
    while let Some(w) = words.next() {
        if w == "--vision-card" {
            card = words.next().and_then(|n| n.parse().ok());
        } else {
            out.push(w.clone());
        }
    }
    if card.is_some() {
        match out.iter().position(|w| w == "--vision") {
            Some(i) if i + 1 < out.len() => out[i + 1] = "gpu".into(),
            _ => out.extend(["--vision".into(), "gpu".into()]),
        }
    }
    (card, out)
}

/// Strata's own picture reader (one it downloaded: its finish mark `.done` beside it, so under the
/// name Strata pins) put where the Strata Po installed looks for it (`<data>/models/`): copied once,
/// with its mark (links to a file need the administrator here). Strata looks for it only there and
/// beside the folder it is given, Po's link to the model, not the user's folder: it downloaded its
/// own (907 MB, 2026-12-08) while the user's was there, and a path in its config is kept only for a
/// file named otherwise. Returns whether it is there.
fn share_picture_reader(reader: &Path, models: &Path) -> Result<bool, String> {
    let (Some(name), mark) = (reader.file_name(), PathBuf::from(format!("{}.done", reader.display()))) else { return Ok(false) };
    if !mark.is_file() {
        return Ok(false);
    }
    let target = models.join(name);
    if !target.is_file() {
        std::fs::create_dir_all(models).map_err(|e| e.to_string())?;
        let part = target.with_extension("gguf.po-part");
        std::fs::copy(reader, &part).map_err(|e| e.to_string())?;
        std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
    }
    let mark_target = PathBuf::from(format!("{}.done", target.display()));
    if !mark_target.is_file() {
        std::fs::copy(&mark, &mark_target).map_err(|e| e.to_string())?;
    }
    Ok(true)
}

/// The context a model starts with when its settings name none, in thousands of tokens: the one its
/// own run config gives (`--max-context`: the user's Strata config, 131072 for theirs), else 64.
/// Before, always 64: a model set up for 128k started at half of it (2026-12-08).
pub fn default_context_k(config: &crate::strata::RunConfig) -> u32 {
    std::fs::read_to_string(&config.path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            let args: Vec<String> = v["args"].as_array()?.iter().filter_map(|a| a.as_str().map(str::to_owned)).collect();
            let at = args.iter().position(|a| a == "--max-context")?;
            args.get(at + 1)?.parse::<u32>().ok()
        })
        .map(|tokens| (tokens / 1024).max(8))
        .unwrap_or(64)
}

/// The shape of a Strata expert profile (`STRP`: version, layers, experts, slots, pairs, then the
/// ranked pairs and a table per layer), when the file is a whole one.
fn profile_shape(path: &Path) -> Option<(u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    let word = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if bytes.get(..4)? != b"STRP" {
        return None;
    }
    let (layers, experts, pairs) = (word(8)?, word(12)?, word(20)?);
    let whole = 24 + 4 * pairs as u64 + 4 * u64::from(layers) * u64::from(experts);
    (bytes.len() as u64 == whole && layers > 0 && experts > 0).then_some((layers, experts))
}

/// The expert profile Strata's setup gave a model (`--expert-profile` of its installed config):
/// the one it ships, learned from nobody's use.
fn shipped_profile(key: &str) -> Option<PathBuf> {
    let config = engine_dir(STRATA).join("install").join(format!("strata-{key}.json"));
    let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(config).ok()?).ok()?;
    let args: Vec<&str> = value["args"].as_array()?.iter().filter_map(|a| a.as_str()).collect();
    let at = args.iter().position(|a| *a == "--expert-profile")?;
    Some(PathBuf::from(args.get(at + 1)?)).filter(|p| p.is_file())
}

/// The expert profile the Strata Po installed learns for a model, in Po's data folder: which
/// experts it keeps on the card is learned from the user's own use and kept from one start to the
/// next (`--expert-profile-save`), and across Strata's updates (the shipped one lives in a version
/// folder an update removes). Without it, every start ranked the experts by the shipped profile
/// and learned nothing: 72 % of the experts found on the card instead of 95 %, 57 tok/s instead
/// of 87 with the same engine and card (2026-12-07).
///
/// Its first start begins from what the user's own Strata learned for the model when it learns
/// one, else from the shipped profile. A profile left damaged (a start stopped while it wrote) is
/// put back from the copy made at the previous start. `None` when there is nothing to start from
/// (the model's first start ever): Strata's own choice then.
pub fn learned_profile(model: &StrataModel) -> Option<PathBuf> {
    learned_profile_in(&strata_data_dir().join("expert-profiles"), model, shipped_profile(&model.profile_key()).as_deref())
}

fn learned_profile_in(dir: &Path, model: &StrataModel, shipped: Option<&Path>) -> Option<PathBuf> {
    let shape = shipped.and_then(profile_shape);
    // A profile for this model: whole, and of the shipped one's shape when that one is known.
    let fits = |p: &Path| profile_shape(p).is_some_and(|s| shape.is_none_or(|want| want == s));
    let file = dir.join(format!("{}.bin", model.profile_key()));
    let backup = file.with_extension("bin.bak");
    if !fits(&file) {
        let seed = match model {
            _ if fits(&backup) => backup.as_path(),
            StrataModel::Files { learned: Some(learned), .. } if fits(learned) => learned.as_path(),
            _ => shipped.filter(|p| fits(p))?,
        };
        std::fs::create_dir_all(dir).ok()?;
        std::fs::copy(seed, &file).ok()?;
    }
    // What the engine may leave half-written if it is stopped while saving.
    let _ = std::fs::copy(&file, &backup);
    Some(file)
}

/// The environment of a Strata Po installed: every folder it would take in the user's profile
/// (its data, its components and their update state, its profiles and logs) inside Po's folder
/// instead. Without it, Strata read the user's own update state: a newer release accepted by
/// their Strata app made it refuse the version Po installs (2026-12-04).
pub fn strata_env() -> Vec<(&'static str, PathBuf)> {
    let home = engine_dir(STRATA).join("home");
    vec![
        ("STRATA_DATA_DIR", strata_data_dir()),
        ("STRATA_COMPONENTS_DIR", engine_dir(STRATA).join("components")),
        ("LOCALAPPDATA", home.join("Local")),
        ("APPDATA", home.join("Roaming")),
    ]
}

/// The release folder of a Strata version: its files, and its signed feed.
pub fn strata_feed(repo: &str, release: &str) -> String {
    format!("https://github.com/{repo}/releases/download/v{}", release.trim_start_matches('v'))
}

/// This system's name in Strata's install manifest.
fn strata_platform() -> &'static str {
    if cfg!(windows) {
        "windows-x86_64"
    } else if cfg!(target_os = "macos") {
        "macos-arm64"
    } else if cfg!(target_arch = "aarch64") {
        "linux-aarch64"
    } else {
        "linux-x86_64"
    }
}

/// The program of a Strata Terminal unpacked in `dir`.
pub fn strata_program(dir: &Path) -> PathBuf {
    dir.join("bin").join(if cfg!(windows) { "strata.cmd" } else { "strata" })
}

/// The program of the Strata Po installed and uses, if any.
pub fn active_strata() -> Option<PathBuf> {
    let active = state(STRATA).active?;
    let program = strata_program(&engine_dir(STRATA).join(active));
    program.is_file().then_some(program)
}

/// Runs a Strata Terminal Po installed, with its own data folder, and gives what it said; an
/// error when it fails.
pub fn run_strata(program: &Path, args: &[&str]) -> Result<String, String> {
    // Its `.cmd` started directly: the standard library quotes and escapes every argument for
    // cmd itself (a space in the profile's path, a `&` or `%` in a folder's name), or refuses one
    // it cannot pass safely. Through `cmd /C`, they were split or interpreted.
    let mut command = std::process::Command::new(program);
    command.args(args);
    for (key, dir) in strata_env() {
        let _ = std::fs::create_dir_all(&dir);
        command.env(key, dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().map_err(|e| format!("{}: {e}", program.display()))?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if output.status.success() { Ok(text) } else { Err(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_owned()) }
}

/// Whether the Strata at `program` (its `bin/strata.cmd`) can read videos: its launcher has
/// `--video` (Strata's opt-in for video through the picture reader). An older one would refuse
/// the flag, and the start with it.
pub fn strata_reads_video(program: &Path) -> bool {
    program
        .parent()
        .and_then(Path::parent)
        .map(|root| root.join("strata_cli").join("launch").join("cmd.py"))
        .and_then(|cmd| std::fs::read_to_string(cmd).ok())
        .is_some_and(|text| text.contains("\"--video\""))
}

/// The port of the Strata Po installed: its own, never the user's (8080).
pub const PO_STRATA_PORT: u16 = 18090;

/// Starts a model with the Strata Po installed: the user's model files used where they are, read
/// only, everything Strata prepares or writes (its pack of the model, the draft layer, their checks)
/// in Po's folder. Strata finds those beside the model (`<data>/models/<tag>` → `<data>`) before
/// `--data-dir`: given the user's own folder, it used the user's draft layer and rewrote its check
/// stamps (2026-12-04). So it is given the model through Po's folder ([`strata_model_link`]).
/// Returns once it serves (the first start fetches the engine for the card, the pack and the draft
/// layer, signed). Blocking.
///
/// `extra`: Strata's own flags an optimization kept (`--split-engine off --kv q4_0`); they replace
/// Po's defaults of the same name.
pub fn launch_strata(program: &Path, model: &StrataModel, context_k: u32, port: u16, extra: &[String]) -> Result<String, String> {
    // Never a reason not to start: without it, a conversation is only read again in full.
    let _ = enable_strata_sessions(&engine_dir(STRATA).join("install"), &strata_sessions_dir());
    let context = format!("{context_k}k");
    let port = port.to_string();
    let (path, size, family, data) = match model {
        StrataModel::Files { dir, size, .. } => (Some(strata_model_link(dir)?.display().to_string()), size.clone(), None, strata_data_dir()),
        StrataModel::Own(own) => {
            // Strata prepares it in `<data>/models/<family>`: a link of that name to the user's
            // files (made for one of their models) would have it write among them - removed first
            // (only the link; it is made again, elsewhere, for their model's next start).
            let folder = own.data_dir.join("models").join(&own.family);
            if std::fs::symlink_metadata(&folder).is_ok_and(|m| is_reparse_point(&m)) {
                remove_link(&folder)?;
            }
            (None, own.size.to_lowercase(), Some(own.family.clone()), own.data_dir.clone())
        }
    };
    // Pictures asked (a kept setting): the user's picture file read where it is, and the reader on
    // the card asked for (or where Strata puts it).
    let (card, extra) = take_vision_card(extra);
    let extra = with_named_drafter(extra);
    let extra = &extra[..];
    let pictures = extra.iter().position(|e| e == "--vision").and_then(|i| extra.get(i + 1)).is_some_and(|v| v != "off");
    if let Some(config) = installed_config(model) {
        if pictures {
            let mode = extra.iter().position(|e| e == "--vision").and_then(|i| extra.get(i + 1)).map_or("on", String::as_str);
            // Strata's own file, where Strata looks for it: no download. Another, named in its config.
            let reader = user_picture_reader(model).filter(|r| !share_picture_reader(r, &data.join("models")).unwrap_or(false));
            place_picture_reader(&config, reader.as_deref(), card, mode)?;
        } else {
            clear_picture_reader(&config)?;
        }
    }
    let data = data.display().to_string();
    let mut args: Vec<&str> = vec!["launch"];
    if let Some(path) = &path {
        args.extend(["--model-path", path.as_str()]);
    }
    args.extend(["--model", size.as_str()]);
    if let Some(family) = &family {
        args.extend(["--family", family.as_str()]);
    }
    args.extend(["--data-dir", &data, "--context", &context]);
    // Po's defaults, unless a kept flag says otherwise.
    for (flag, value) in [("--vision", "off"), ("--tune", "skip")] {
        if !extra.iter().any(|e| e == flag) {
            args.extend([flag, value]);
        }
    }
    // Videos too, with pictures, when this Strata reads them (its launcher knows `--video`):
    // Po watches a video apart (`watch_video`), so one never fills a conversation.
    if pictures && !extra.iter().any(|e| e == "--video") && strata_reads_video(program) {
        args.extend(["--video", "on"]);
    }
    args.extend(extra.iter().map(String::as_str));
    // The expert profile learned from the user's use, kept by Po (unless a kept flag names one).
    let profile_sets: Vec<String> = learned_profile(model)
        .filter(|_| !extra.iter().any(|e| e.starts_with("expert-profile")))
        .map(|p| vec!["--set".into(), format!("expert-profile={}", p.display()), "--set".into(), format!("expert-profile-save={}", p.display())])
        .unwrap_or_default();
    args.extend(profile_sets.iter().map(String::as_str));
    args.extend(["--access", "local", "--port", &port, "--no-tui", "--yes"]);
    run_strata(program, &args)
}

/// Where the Strata Po installed saves a conversation's cache for Po (`POST /slots/0?action=save`).
pub fn strata_sessions_dir() -> PathBuf {
    strata_data_dir().join("sessions")
}

/// Turns Strata's session files on for each model the Strata Po installed runs: its installed
/// run configs (`strata-<model>.json`, which every start derives its own from) get
/// `slot_save_path` when they have none. Strata has no launch option for it and leaves it off:
/// Po could not save a conversation's cache, and a long one was read again in full after every
/// load of the model (tens of seconds at 100k tokens instead of under a second, 2026-12-07).
/// Done before each start: an update of Strata writes its configs again. A path set by hand is
/// kept. Returns how many configs were changed.
pub fn enable_strata_sessions(install: &Path, sessions: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(sessions).map_err(|e| e.to_string())?;
    let mut changed = 0;
    for entry in std::fs::read_dir(install).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("strata-") && name.ends_with(".json")) {
            continue;
        }
        let path = entry.path();
        let Some(mut config) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { continue };
        let Some(object) = config.as_object_mut() else { continue };
        if object.get("slot_save_path").and_then(|v| v.as_str()).is_some_and(|v| !v.trim().is_empty()) {
            continue;
        }
        object.insert("slot_save_path".into(), serde_json::Value::String(sessions.display().to_string()));
        let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
        // Written aside then swapped in: a start reading it never sees half a file.
        let fresh = path.with_extension("json.po-new");
        std::fs::write(&fresh, text).map_err(|e| e.to_string())?;
        std::fs::rename(&fresh, &path).map_err(|e| e.to_string())?;
        changed += 1;
    }
    Ok(changed)
}

/// The user's model folder seen from Po's Strata data (`<po data>/models/<tag>`): a junction on
/// Windows (no rights needed, across disks), a symbolic link elsewhere. The files stay where they
/// are; only the folder Strata believes they sit in is Po's.
pub fn strata_model_link(model_dir: &Path) -> Result<PathBuf, String> {
    let tag = model_dir.file_name().ok_or("no model folder")?;
    let models = strata_data_dir().join("models");
    std::fs::create_dir_all(&models).map_err(|e| e.to_string())?;
    let link = models.join(tag);
    // Already there and pointing at this folder: kept; pointing elsewhere, or nowhere any more (the
    // folder moved, a disk unplugged): replaced. Read without following it (`read_link` reads a
    // junction whose target is gone; `exists` follows it and says no).
    if let Ok(target) = std::fs::read_link(&link) {
        if same_dir(&target, model_dir) && model_dir.is_dir() {
            return Ok(link);
        }
        remove_link(&link)?;
    } else if let Ok(meta) = std::fs::symlink_metadata(&link) {
        if is_reparse_point(&meta) {
            remove_link(&link)?;
        } else if meta.is_dir() && std::fs::read_dir(&link).is_ok_and(|mut d| d.next().is_none()) {
            // An empty folder left by a creation that failed half-way: never one with files.
            std::fs::remove_dir(&link).map_err(|e| e.to_string())?;
        } else {
            return Err(format!("{} exists and is not a link", link.display()));
        }
    }
    // Made by the system call itself, no shell: nothing in a path is interpreted. It makes the
    // folder, then turns it into the link: a failure in between leaves the empty folder, removed.
    #[cfg(windows)]
    if let Err(e) = junction::create(model_dir, &link) {
        if std::fs::symlink_metadata(&link).is_ok_and(|m| m.is_dir() && !is_reparse_point(&m)) {
            let _ = std::fs::remove_dir(&link);
        }
        return Err(format!("{}: {e}", link.display()));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(model_dir, &link).map_err(|e| e.to_string())?;
    Ok(link)
}

/// A link of any kind (a junction, a symbolic link), seen without following it.
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let clean = |p: &Path| p.display().to_string().trim_start_matches(r"\\?\").trim_end_matches(['\\', '/']).to_lowercase();
    clean(a) == clean(b)
}

/// Removes a link to a folder, never what it points at.
fn remove_link(link: &Path) -> Result<(), String> {
    // A junction or a directory link goes with remove_dir (which never empties its target);
    // a file-like symbolic link with remove_file.
    std::fs::remove_dir(link).or_else(|_| std::fs::remove_file(link)).map_err(|e| e.to_string())
}

/// Stops the model the Strata Po installed serves on `port`.
pub fn stop_strata(program: &Path, port: u16) -> Result<String, String> {
    let _activity = crate::activity::begin(format!("Strata :{port}"), crate::activity::Action::Stop, "");
    run_strata(program, &["launch", "--stop", "--port", &port.to_string()])
}

/// Plans a Strata install: its control package for this system, as the release's manifest names
/// it, with the SHA-256 the manifest gives.
pub async fn plan_strata(repo: &str, release: &str) -> Result<Plan, String> {
    let feed = strata_feed(repo, release);
    let manifest = client()
        .get(format!("{feed}/install-manifest.txt"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Strata {release}: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let platform = strata_platform();
    let line = manifest.lines().find(|l| l.split_whitespace().next() == Some(platform)).ok_or_else(|| format!("Strata {release}: nothing for {platform}"))?;
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 5 || f[3].len() != 64 {
        return Err(format!("Strata {release}: unreadable manifest line"));
    }
    Ok(Plan {
        release: release.trim_start_matches('v').to_owned(),
        build: f[1].to_owned(),
        backend: "control".into(),
        assets: vec![Asset { name: f[2].to_owned(), url: format!("{feed}/{}", f[2]), size: f[4].parse().unwrap_or(0), sha256: f[3].to_lowercase() }],
    })
}

/// Installs a planned Strata in Po's folder: its package downloaded and checked, unpacked, and
/// the release's signed feed verified by the package itself before it is put in place and used.
/// The engine for the card and the model are fetched by Strata when a model is first started.
pub async fn install_strata(repo: &str, plan: &Plan, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync)) -> Result<Install, String> {
    let _lock = Lock::take(STRATA)?;
    let base = engine_dir(STRATA);
    let folder = format!("{}-control-{}", plan.release, plan.build);
    let target = base.join(&folder);
    if target.join("receipt.json").is_file() {
        use_version(STRATA, &folder)?;
        return installs(STRATA).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed".into());
    }
    let staging = base.join(".staging").join(&folder);
    let _ = std::fs::remove_dir_all(&staging);
    let downloads = base.join(".staging").join(format!("{folder}-dl"));
    let _ = std::fs::remove_dir_all(&downloads);
    std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let total = plan.bytes();
    let mut done = 0;
    let mut archives = Vec::new();
    for asset in &plan.assets {
        archives.push(download(asset, &downloads, &mut done, total, progress).await?);
    }
    progress(Stage::Extracting, done, total);
    let unpacked = base.join(".staging").join(format!("{folder}-unpacked"));
    let _ = std::fs::remove_dir_all(&unpacked);
    for archive in &archives {
        let (archive, into) = (archive.clone(), unpacked.clone());
        tokio::task::spawn_blocking(move || unzip(&archive, &into)).await.map_err(|e| e.to_string())??;
    }
    // The package at the archive's root, or in one folder of it.
    let root = if strata_program(&unpacked).is_file() {
        unpacked.clone()
    } else {
        std::fs::read_dir(&unpacked)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| strata_program(p).is_file())
            .ok_or_else(|| format!("Strata {}: the archive is not a Strata Terminal", plan.release))?
    };
    std::fs::rename(&root, &staging).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&unpacked);
    let _ = std::fs::remove_dir_all(&downloads);
    progress(Stage::Testing, done, total);
    std::fs::create_dir_all(strata_data_dir()).map_err(|e| e.to_string())?;
    let program = strata_program(&staging);
    let feed = strata_feed(repo, &plan.release);
    let checked = {
        let program = program.clone();
        tokio::task::spawn_blocking(move || run_strata(&program, &["update", "--check", "--no-engine", "--feed", &feed])).await.map_err(|e| e.to_string())?
    };
    if let Err(why) = checked {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("Strata {}: the release's signed feed could not be verified ({why}); nothing was installed", plan.release));
    }
    progress(Stage::Activating, done, total);
    let receipt = Receipt {
        release: plan.release.clone(),
        build: plan.build.clone(),
        backend: plan.backend.clone(),
        assets: plan.assets.iter().map(|a| (a.name.clone(), a.sha256.clone())).collect(),
        installed_at: chrono_now(),
        po: env!("CARGO_PKG_VERSION").into(),
    };
    std::fs::write(staging.join("receipt.json"), serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&staging, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    use_version(STRATA, &folder)?;
    progress(Stage::Done, done, total);
    installs(STRATA).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed, but not found again".into())
}

/// Installs a planned version of llama.cpp and makes it the one used (the previous one kept to go
/// back). `progress` gets the stage and the bytes so far.
pub async fn install_llama(plan: &Plan, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync)) -> Result<Install, String> {
    let _lock = Lock::take(LLAMA)?;
    let base = engine_dir(LLAMA);
    let folder = plan.folder();
    let target = base.join(&folder);
    if target.join("receipt.json").is_file() {
        use_version(LLAMA, &folder)?;
        return installs(LLAMA).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed".into());
    }
    let staging = base.join(".staging").join(&folder);
    let _ = std::fs::remove_dir_all(&staging);
    let downloads = staging.join("dl");
    std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let total = plan.bytes();
    let mut done = 0;
    let mut archives = Vec::new();
    for asset in &plan.assets {
        archives.push(download(asset, &downloads, &mut done, total, progress).await?);
    }
    progress(Stage::Extracting, done, total);
    let bin = staging.join("bin");
    for archive in &archives {
        let (archive, bin) = (archive.clone(), bin.clone());
        tokio::task::spawn_blocking(move || unzip(&archive, &bin)).await.map_err(|e| e.to_string())??;
    }
    // Some builds put their files in a folder of their own: the server is looked for.
    let exe = find_exe(&bin).ok_or_else(|| format!("{}: no {} in the archives", plan.folder(), server_exe()))?;
    progress(Stage::Testing, done, total);
    let version = try_server(&exe, &["--version"])?;
    let number = plan.build.trim_start_matches('b');
    if !version.contains(&format!("build {number}")) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("the installed server does not say build {number}: {}", version.lines().last().unwrap_or("").trim()));
    }
    if plan.backend.starts_with("cuda") {
        let devices = try_server(&exe, &["--list-devices"])?;
        if !devices.to_ascii_lowercase().contains("cuda") {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("the CUDA build sees no card here: {}", devices.lines().last().unwrap_or("").trim()));
        }
    }
    progress(Stage::Activating, done, total);
    let _ = std::fs::remove_dir_all(&downloads);
    let receipt = Receipt {
        release: plan.release.clone(),
        build: plan.build.clone(),
        backend: plan.backend.clone(),
        assets: plan.assets.iter().map(|a| (a.name.clone(), a.sha256.clone())).collect(),
        installed_at: chrono_now(),
        po: env!("CARGO_PKG_VERSION").into(),
    };
    std::fs::write(staging.join("receipt.json"), serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    // The server in `bin` directly, wherever the archive had it.
    if exe.parent() != Some(bin.as_path()) {
        let inner = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        let flat = staging.join("bin-flat");
        std::fs::rename(&inner, &flat).map_err(|e| e.to_string())?;
        std::fs::remove_dir_all(&bin).map_err(|e| e.to_string())?;
        std::fs::rename(&flat, &bin).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    use_version(LLAMA, &folder)?;
    progress(Stage::Done, done, total);
    installs(LLAMA).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed, but not found again".into())
}

/// The backend of a build, from the libraries beside its server (CUDA runtime 13 or 12, Vulkan).
fn backend_of(bin: &Path) -> String {
    let names: Vec<String> = std::fs::read_dir(bin).map(|e| e.flatten().map(|f| f.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
    let has = |prefix: &str| names.iter().any(|n| n.starts_with(prefix));
    if has("cudart64_13") || has("cublas64_13") {
        "cuda-13.5".into()
    } else if has("cudart64_12") || has("cublas64_12") {
        "cuda-12.4".into()
    } else if has("ggml-vulkan") {
        "vulkan".into()
    } else {
        "cpu".into()
    }
}

// ---- ComfyUI (the Studio's engine) ----

/// ComfyUI's folder under [`root`].
pub const COMFY: &str = "comfyui";

/// The portable build for this machine: NVIDIA with a recent driver (CUDA 13), CUDA 12.6 with an
/// older one, else AMD or Intel.
pub fn comfy_variant(nvidia_driver: Option<f32>) -> &'static str {
    match nvidia_driver {
        Some(driver) if driver >= 580.0 => "nvidia",
        Some(_) => "nvidia_cu126",
        None => "amd",
    }
}

/// Plans a ComfyUI install: the latest stable portable build (or `release`), its SHA-256 from
/// GitHub.
pub async fn plan_comfy(release_tag: Option<&str>, variant: &str) -> Result<Plan, String> {
    let repo = "Comfy-Org/ComfyUI";
    let found = release(repo, &release_tag.map_or("latest".into(), |t| format!("tags/{t}"))).await?;
    let name = format!("ComfyUI_windows_portable_{variant}.7z");
    let asset = found.assets.iter().find(|a| a.name == name).ok_or_else(|| format!("{}: no file {name}", found.tag_name))?;
    let sha256 = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).ok_or_else(|| format!("{name}: no checksum to verify it against - refused"))?;
    Ok(Plan {
        release: found.tag_name.clone(),
        build: found.tag_name,
        backend: variant.to_owned(),
        assets: vec![Asset { name, url: asset.browser_download_url.clone(), size: asset.size, sha256: sha256.to_lowercase() }],
    })
}

/// Where an installed ComfyUI is: its `ComfyUI` folder and its own Python.
pub fn comfy_paths(install: &Path) -> Option<(PathBuf, PathBuf)> {
    let base = std::fs::read_dir(install).ok()?.flatten().map(|e| e.path()).find(|p| p.join("python_embeded").is_dir()).or_else(|| install.join("python_embeded").is_dir().then(|| install.to_path_buf()))?;
    let python = base.join("python_embeded").join("python.exe");
    let comfy = base.join("ComfyUI");
    (python.is_file() && comfy.join("main.py").is_file()).then_some((comfy, python))
}

/// The ComfyUI Po installed and uses: its folder and Python.
pub fn active_comfy() -> Option<(PathBuf, PathBuf)> {
    let active = state(COMFY).active?;
    comfy_paths(&engine_dir(COMFY).join(active))
}

/// Installs a planned ComfyUI and makes it the one used (the previous kept to go back): the
/// archive checked, unpacked, then tried - its Python must load PyTorch and see CUDA on NVIDIA.
pub async fn install_comfy(plan: &Plan, progress: &(dyn Fn(Stage, u64, u64) + Send + Sync)) -> Result<Install, String> {
    let _lock = Lock::take(COMFY)?;
    let base = engine_dir(COMFY);
    let folder = format!("{}-{}", plan.release, plan.backend);
    let target = base.join(&folder);
    if target.join("receipt.json").is_file() {
        use_version(COMFY, &folder)?;
        return installs(COMFY).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed".into());
    }
    let staging = base.join(".staging").join(&folder);
    let _ = std::fs::remove_dir_all(&staging);
    let downloads = staging.join("dl");
    std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let total = plan.bytes();
    let mut done = 0;
    let mut archives = Vec::new();
    for asset in &plan.assets {
        archives.push(download(asset, &downloads, &mut done, total, progress).await?);
    }
    progress(Stage::Extracting, done, total);
    for archive in archives {
        let into = staging.clone();
        tokio::task::spawn_blocking(move || sevenz_rust2::decompress_file(&archive, &into).map_err(|e| format!("{}: {e}", archive.display())))
            .await
            .map_err(|e| e.to_string())??;
    }
    let _ = std::fs::remove_dir_all(&downloads);
    progress(Stage::Testing, done, total);
    let (_, python) = comfy_paths(&staging).ok_or("the archive holds no ComfyUI with its Python")?;
    let probe = try_server(&python, &["-c", "import torch; print('torch', torch.__version__, torch.cuda.is_available())"])?;
    if plan.backend.starts_with("nvidia") && !probe.contains("True") {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("ComfyUI's PyTorch sees no NVIDIA card here: {}", probe.lines().last().unwrap_or("").trim()));
    }
    progress(Stage::Activating, done, total);
    let receipt = Receipt {
        release: plan.release.clone(),
        build: plan.build.clone(),
        backend: plan.backend.clone(),
        assets: plan.assets.iter().map(|a| (a.name.clone(), a.sha256.clone())).collect(),
        installed_at: chrono_now(),
        po: env!("CARGO_PKG_VERSION").into(),
    };
    std::fs::write(staging.join("receipt.json"), serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&staging, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    use_version(COMFY, &folder)?;
    progress(Stage::Done, done, total);
    installs(COMFY).into_iter().find(|i| i.folder == folder).ok_or_else(|| "installed, but not found again".into())
}

fn find_exe(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join(server_exe());
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| find_exe(&e.path()))
}

fn chrono_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    format!("{secs}")
}

/// Takes an install made by hand into Po's register (the first one, made before Po could): the
/// folder `v1.1.0` with `bin\llama-server.exe` becomes a version like the others.
pub fn adopt_existing() {
    let base = engine_dir(LLAMA);
    let Ok(entries) = std::fs::read_dir(&base) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let exe = path.join("bin").join(server_exe());
        if path.join("receipt.json").is_file() || !exe.is_file() {
            continue;
        }
        let Ok(version) = try_server(&exe, &["--version"]) else { continue };
        let Some(build) = version.split("build ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).filter(|b| !b.is_empty()) else { continue };
        let release = entry.file_name().to_string_lossy().split('-').next().unwrap_or("").to_owned();
        let backend = backend_of(&path.join("bin"));
        let receipt = Receipt { release, build: format!("b{build}"), backend, installed_at: chrono_now(), po: env!("CARGO_PKG_VERSION").into(), ..Receipt::default() };
        let _ = std::fs::remove_dir_all(path.join("dl"));
        // Named as an install of Po would be, so that installing that version finds it.
        let named = base.join(format!("{}-{}-{}", receipt.release, receipt.build, receipt.backend));
        let path = if !named.exists() && std::fs::rename(&path, &named).is_ok() { named } else { path };
        if let Ok(text) = serde_json::to_string_pretty(&receipt) {
            let _ = std::fs::write(path.join("receipt.json"), text);
        }
    }
    if state(LLAMA).active.is_none()
        && let Some(first) = installs(LLAMA).first()
    {
        let _ = use_version(LLAMA, &first.folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole expert profile of `layers` x `experts`, its first pair `first`.
    fn profile(path: &Path, layers: u32, experts: u32, first: u16) {
        let pairs = layers * experts;
        let mut bytes = b"STRP".to_vec();
        for w in [1, layers, experts, pairs, pairs] {
            bytes.extend(w.to_le_bytes());
        }
        bytes.extend(first.to_le_bytes());
        bytes.resize(24 + 4 * pairs as usize + 4 * (layers * experts) as usize, 0);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn the_pictures_go_on_the_card_asked_for_and_strata_s_own_file_is_never_downloaded_again() {
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("theirs").join("models");
        std::fs::create_dir_all(theirs.join("IQ3_XXS")).unwrap();
        std::fs::write(theirs.join("mmproj-M-BF16.gguf"), b"reader").unwrap();
        let model = StrataModel::Files { dir: theirs.join("IQ3_XXS"), size: "iq3_xxs".into(), learned: None };
        let reader = user_picture_reader(&model).unwrap();
        assert_eq!(reader, theirs.join("mmproj-M-BF16.gguf"), "found in the folder above the model's");
        let own = StrataModel::Own(crate::strata::PoLaunch { family: "f".into(), size: "s".into(), data_dir: dir.path().into() });
        assert!(user_picture_reader(&own).is_none(), "a model Strata downloaded has its own");

        let config = dir.path().join("strata-iq3_xxs.json");
        std::fs::write(&config, r#"{"args": ["--kv", "int8"], "gpu": 1, "vision": {"exe": "v.exe", "max_tokens": 300}}"#).unwrap();
        assert!(place_picture_reader(&config, Some(&reader), Some(0), "gpu").unwrap());
        let read = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(read()["vision"]["cuda_device"], 0);
        assert_eq!(read()["vision"]["mmproj"], reader.display().to_string());
        assert_eq!(read()["vision"]["max_tokens"], 300, "the rest of the section stays");
        assert_eq!(read()["gpu"], 1);
        assert!(!place_picture_reader(&config, Some(&reader), Some(0), "gpu").unwrap(), "unchanged: not written");
        assert!(place_picture_reader(&config, None, None, "gpu").unwrap());
        assert!(read()["vision"].get("cuda_device").is_none(), "no card asked: Strata's choice");
        assert!(!clear_picture_reader(&config).unwrap(), "a section Strata wrote stays");
        std::fs::write(&config, r#"{"args": [], "vision": {"mmproj": "m.gguf", "cuda_device": 0}}"#).unwrap();
        assert!(clear_picture_reader(&config).unwrap());
        assert!(read().get("vision").is_none(), "only Po's: taken out with the pictures off");
        // Half a section (no reader) says the other place: Strata's setup then runs and writes it
        // whole, instead of a start on it (KeyError: 'exe').
        std::fs::write(&config, r#"{"args": [], "vision": {"mmproj": "m.gguf"}}"#).unwrap();
        assert!(place_picture_reader(&config, None, None, "cpu").unwrap());
        assert_eq!(read()["vision"]["gpu"], true);
        assert!(place_picture_reader(&config, None, Some(0), "gpu").unwrap());
        assert_eq!(read()["vision"]["gpu"], false);
        assert!(place_picture_reader(&config, None, None, "on").unwrap());
        assert!(read().get("vision").is_none(), "Strata's choice: no half section");

        // Strata's own file (its finish mark beside it) copied once where Po's Strata looks for it.
        let models = dir.path().join("po-data").join("models");
        assert!(!share_picture_reader(&reader, &models).unwrap(), "no mark: a file of the user's own, named in the config");
        std::fs::write(theirs.join("mmproj-M-BF16.gguf.done"), b"sha256 x").unwrap();
        assert!(share_picture_reader(&reader, &models).unwrap());
        assert_eq!(std::fs::read(models.join("mmproj-M-BF16.gguf")).unwrap(), b"reader");
        assert!(models.join("mmproj-M-BF16.gguf.done").is_file());
        assert!(share_picture_reader(&reader, &models).unwrap(), "there already: nothing copied again");

        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>();
        assert_eq!(take_vision_card(&words(&["--set", "a=1", "--vision-card", "0"])), (Some(0), words(&["--set", "a=1", "--vision", "gpu"])));
        assert_eq!(take_vision_card(&words(&["--vision", "cpu", "--vision-card", "2"])), (Some(2), words(&["--vision", "gpu"])));
        assert_eq!(take_vision_card(&words(&["--vision", "cpu"])), (None, words(&["--vision", "cpu"])));
        assert_eq!(with_named_drafter(words(&["--set", "a=1"])), words(&["--set", "a=1", "--drafting", "auto"]), "no drafter kept: Strata's choice, named");
        assert_eq!(with_named_drafter(words(&["--drafting", "dflash2"])), words(&["--drafting", "dflash2"]));
    }

    #[test]
    fn a_strata_reads_videos_when_its_launcher_knows_the_flag() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("bin").join("strata.cmd");
        assert!(!strata_reads_video(&program), "no launcher: no video");
        let cmd = dir.path().join("strata_cli").join("launch");
        std::fs::create_dir_all(&cmd).unwrap();
        std::fs::write(cmd.join("cmd.py"), "g.add_argument(\"--vision\", ...)").unwrap();
        assert!(!strata_reads_video(&program), "an older Strata would refuse --video");
        std::fs::write(cmd.join("cmd.py"), "g.add_argument(\"--video\", type=...)").unwrap();
        assert!(strata_reads_video(&program));
    }

    #[test]
    fn a_model_without_a_context_of_its_own_starts_with_its_config_s() {
        let dir = tempfile::tempdir().unwrap();
        let config = |args: &str| {
            let path = dir.path().join("strata-iq3_xxs.json");
            std::fs::write(&path, format!(r#"{{"args": {args}}}"#)).unwrap();
            crate::strata::RunConfig {
                path,
                tag: "iq3_xxs".into(),
                model_name: "m".into(),
                port: 8080,
                model_files: Vec::new(),
                missing: Vec::new(),
                shard1_bytes: 0,
                size_bytes: 0,
                quant: None,
                gpus: Vec::new(),
                engine_exe: None,
                mtp: false,
                variant: None,
                po_launch: None,
            }
        };
        assert_eq!(default_context_k(&config(r#"["--kv", "int8", "--max-context", "131072"]"#)), 128);
        assert_eq!(default_context_k(&config(r#"["--kv", "int8"]"#)), 64);
    }

    #[test]
    fn a_learned_expert_profile_starts_from_the_user_s_and_survives_a_damaged_save() {
        let dir = tempfile::tempdir().unwrap();
        let (shipped, theirs, keep) = (dir.path().join("shipped.bin"), dir.path().join("theirs.bin"), dir.path().join("po"));
        profile(&shipped, 4, 8, 1);
        profile(&theirs, 4, 8, 2);
        let files = |learned: Option<PathBuf>| StrataModel::Files { dir: dir.path().into(), size: "IQ3_XXS".into(), learned };
        let first = |p: &Path| std::fs::read(p).unwrap()[24];

        // The user's own Strata learned one: it is where Po's begins, copied (theirs never written).
        let file = learned_profile_in(&keep, &files(Some(theirs.clone())), Some(&shipped)).unwrap();
        assert_eq!(file, keep.join("iq3_xxs.bin"));
        assert_eq!(first(&file), 2);
        // Learned since: kept as it is at the next start, whatever the seeds say.
        profile(&file, 4, 8, 3);
        assert_eq!(first(&learned_profile_in(&keep, &files(Some(theirs.clone())), Some(&shipped)).unwrap()), 3);
        // Cut short while the engine wrote it: put back from the copy of the previous start.
        std::fs::write(&file, b"STRP").unwrap();
        assert_eq!(first(&learned_profile_in(&keep, &files(None), Some(&shipped)).unwrap()), 3);

        // Another model, theirs of another shape: the shipped one.
        profile(&theirs, 2, 8, 2);
        let other = StrataModel::Own(crate::strata::PoLaunch { family: "qwen4".into(), size: "Compact".into(), data_dir: dir.path().into() });
        let file = learned_profile_in(&keep, &files(Some(theirs)), None).unwrap();
        assert_eq!(first(&file), 3, "no shipped one known: the kept one stays");
        let file = learned_profile_in(&keep, &other, Some(&shipped)).unwrap();
        assert_eq!(file, keep.join("qwen4-compact.bin"));
        assert_eq!(first(&file), 1);
        // Nothing to start from: Strata's own choice.
        assert!(learned_profile_in(&dir.path().join("none"), &files(None), None).is_none());
    }

    /// Tests that touch the engines folder each get their own, through `PO_ENGINES_DIR`: run one at a time.
    static ROOT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn comfyui_s_build_is_chosen_from_the_driver() {
        assert_eq!(comfy_variant(Some(621.4)), "nvidia");
        assert_eq!(comfy_variant(Some(560.0)), "nvidia_cu126");
        assert_eq!(comfy_variant(None), "amd");
    }

    #[test]
    fn the_build_is_chosen_from_the_driver() {
        assert_eq!(backend_for(Some(621.4), false), "cuda-13.5");
        assert_eq!(backend_for(Some(551.0), false), "cuda-12.4");
        assert_eq!(backend_for(Some(470.0), false), "vulkan");
        assert_eq!(backend_for(None, true), "vulkan");
        assert_eq!(backend_for(None, false), "cpu");
        assert_eq!(asset_names("b12774", "cuda-13.5"), vec!["llama-b12774-bin-win-cuda-13.5-x64.zip", "cudart-llama-bin-win-cuda-13.5-x64.zip"]);
        assert_eq!(asset_names("b12774", "vulkan"), vec!["llama-b12774-bin-win-vulkan-x64.zip"]);
    }

    #[test]
    fn the_strata_po_installed_saves_its_sessions_in_po_s_folder() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        let sessions = dir.path().join("data").join("sessions");
        std::fs::write(install.join("strata-iq3_xxs.json"), r#"{"port": 8080, "args": ["--kv", "int8"], "slot_save_path": null}"#).unwrap();
        std::fs::write(install.join("strata-own.json"), r#"{"port": 8080, "slot_save_path": "D:/mine"}"#).unwrap();
        std::fs::write(install.join("strata-broken.json"), "{ not json").unwrap();
        std::fs::write(install.join("other.json"), r#"{"port": 1}"#).unwrap();
        assert_eq!(enable_strata_sessions(&install, &sessions).unwrap(), 1);
        assert!(sessions.is_dir(), "the folder exists before the server checks it");
        let read = |name: &str| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(install.join(name)).unwrap()).unwrap();
        let config = read("strata-iq3_xxs.json");
        assert_eq!(config["slot_save_path"].as_str().unwrap(), sessions.display().to_string());
        assert_eq!(config["args"][1], "int8", "the rest kept");
        assert_eq!(read("strata-own.json")["slot_save_path"], "D:/mine", "a path set by hand is kept");
        assert_eq!(std::fs::read_to_string(install.join("strata-broken.json")).unwrap(), "{ not json", "never rewritten");
        assert!(read("other.json").get("slot_save_path").is_none(), "only Strata's run configs");
        assert_eq!(enable_strata_sessions(&install, &sessions).unwrap(), 0, "once is enough");
    }

    #[test]
    fn the_model_folder_is_linked_into_po_s_strata_data_whatever_its_name() {
        let _one = ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // A profile path with a space, model folders with what a shell would interpret.
        let engines = dir.path().join("John Doe").join("engines");
        // SAFETY: tests touching PO_ENGINES_DIR hold ROOT.
        unsafe { std::env::set_var("PO_ENGINES_DIR", &engines) };
        unsafe { std::env::set_var("PO_STRATA_DATA_DIR", engines.join("strata-data-of-the-test")) };
        let first = dir.path().join("models").join("R&D %PATH%");
        let second = dir.path().join("other").join("R&D %PATH%");
        for (folder, text) in [(&first, "one"), (&second, "two")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("model.gguf"), text).unwrap();
        }
        let link = strata_model_link(&first).unwrap();
        assert_eq!(link, strata_data_dir().join("models").join("R&D %PATH%"));
        assert_eq!(std::fs::read_to_string(link.join("model.gguf")).unwrap(), "one", "the files read through the link");
        assert_eq!(strata_model_link(&first).unwrap(), link, "kept when it already points there");
        // Another folder of the same name: the link is replaced, the first folder's files kept.
        strata_model_link(&second).unwrap();
        assert_eq!(std::fs::read_to_string(link.join("model.gguf")).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(first.join("model.gguf")).unwrap(), "one", "a link removed never empties its target");
        // The folder it points to gone (moved, a disk unplugged): the link is replaced.
        let third = dir.path().join("third").join("R&D %PATH%");
        std::fs::create_dir_all(&third).unwrap();
        std::fs::write(third.join("model.gguf"), "three").unwrap();
        std::fs::remove_dir_all(&second).unwrap();
        strata_model_link(&third).unwrap();
        assert_eq!(std::fs::read_to_string(link.join("model.gguf")).unwrap(), "three");
        // An empty folder left by a failed creation is replaced; one with files never is.
        let leftover = strata_data_dir().join("models").join("empty");
        std::fs::create_dir_all(&leftover).unwrap();
        let empty = dir.path().join("y").join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        strata_model_link(&empty).unwrap();
        // A real folder in its place is never removed.
        let real = strata_data_dir().join("models").join("mine");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("keep.txt"), "user's").unwrap();
        let mine = dir.path().join("x").join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        assert!(strata_model_link(&mine).is_err());
        assert!(real.is_dir());
        unsafe {
            std::env::remove_var("PO_ENGINES_DIR");
            std::env::remove_var("PO_STRATA_DATA_DIR");
        }
    }

    /// Strata's `.cmd` gets every argument whole: a space in a path, a `&` or `%` in a name.
    #[cfg(windows)]
    #[test]
    fn strata_s_launcher_gets_its_arguments_untouched() {
        let _one = ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests touching PO_ENGINES_DIR hold ROOT.
        unsafe { std::env::set_var("PO_ENGINES_DIR", dir.path().join("e")) };
        unsafe { std::env::set_var("PO_STRATA_DATA_DIR", dir.path().join("strata-data-of-the-test")) };
        let bin = dir.path().join("John Doe").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("strata.cmd");
        std::fs::write(&program, "@echo off\r\necho [%1] [%2] [%3]\r\n").unwrap();
        let out = run_strata(&program, &[r"C:\Users\John Doe\m", "R&D", "100%"]).unwrap();
        unsafe {
            std::env::remove_var("PO_ENGINES_DIR");
            std::env::remove_var("PO_STRATA_DATA_DIR");
        }
        assert!(out.contains("John Doe"), "{out}");
        assert!(out.contains("R&D"), "{out}");
        assert!(out.contains("100%"), "{out}");
    }

    #[test]
    fn the_models_po_s_strata_prepared_itself_are_po_s_models() {
        let _one = ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests touching PO_ENGINES_DIR hold ROOT.
        unsafe { std::env::set_var("PO_ENGINES_DIR", dir.path().join("engines")) };
        unsafe { std::env::set_var("PO_STRATA_DATA_DIR", dir.path().join("strata-data-of-the-test")) };
        // The Strata Po installed: its models are only listed when it is there.
        assert!(po_strata_configs().is_empty(), "no Strata of Po's: none");
        let version = engine_dir(STRATA).join("0.2.27-control");
        std::fs::create_dir_all(strata_program(&version).parent().unwrap()).unwrap();
        std::fs::write(strata_program(&version), "@echo off").unwrap();
        std::fs::write(version.join("receipt.json"), serde_json::to_string(&Receipt { release: "0.2.27".into(), ..Receipt::default() }).unwrap()).unwrap();
        use_version(STRATA, "0.2.27-control").unwrap();
        let launch = strata_launch_dir();
        std::fs::create_dir_all(&launch).unwrap();
        let data = dir.path().join("po-strata-data");
        let model = data.join("models").join("qwen4-35b-a3b").join("Qwen4-35B-A3B-Compact.strata");
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(&model, b"weights").unwrap();
        let json = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        // Downloaded by Strata itself: one of Po's models.
        std::fs::write(launch.join("compact-64k.choices.json"), json(serde_json::json!({"family": "qwen4-35b-a3b", "model": "Compact", "model_path": null, "data_dir": data, "gpus": [1]}))).unwrap();
        std::fs::write(launch.join("compact-64k.json"), json(serde_json::json!({"model_name": "qwen4-35b-a3b-compact", "args": ["--model", model, "--max-ctx", "65536"]}))).unwrap();
        // Started from the user's files: their own config lists it already.
        std::fs::write(launch.join("iq3_xxs-64k.choices.json"), json(serde_json::json!({"family": "qwen", "model": "IQ3_XXS", "model_path": r"C:\x\IQ3_XXS"}))).unwrap();
        std::fs::write(launch.join("iq3_xxs-64k.json"), json(serde_json::json!({"model_name": "qwen3.8-flash-next-iq3_xxs", "args": []}))).unwrap();
        let configs = po_strata_configs();
        unsafe {
            std::env::remove_var("PO_ENGINES_DIR");
            std::env::remove_var("PO_STRATA_DATA_DIR");
        }
        assert_eq!(configs.len(), 1, "{configs:?}");
        let c = &configs[0];
        assert_eq!(c.model_name, "qwen4-35b-a3b-compact");
        assert_eq!(c.port, PO_STRATA_PORT);
        assert_eq!(c.gpus, [1]);
        assert!(c.is_complete(), "its file is there");
        assert_eq!(c.po_launch, Some(crate::strata::PoLaunch { family: "qwen4-35b-a3b".into(), size: "Compact".into(), data_dir: data }));
        assert!(matches!(StrataModel::of(c), Some(StrataModel::Own(_))), "only Po's Strata starts it, by family and size");
    }

    #[test]
    fn versions_are_used_gone_back_to_and_the_one_in_use_never_removed() {
        let _one = ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: tests touching PO_ENGINES_DIR hold ROOT.
        unsafe { std::env::set_var("PO_ENGINES_DIR", dir.path()) };
        unsafe { std::env::set_var("PO_STRATA_DATA_DIR", dir.path().join("strata-data-of-the-test")) };
        for folder in ["v1.0.0-b1-cpu", "v1.1.0-b2-cpu"] {
            let path = dir.path().join(LLAMA).join(folder);
            std::fs::create_dir_all(path.join("bin")).unwrap();
            std::fs::write(path.join("receipt.json"), serde_json::to_string(&Receipt { release: folder.into(), ..Receipt::default() }).unwrap()).unwrap();
        }
        use_version(LLAMA, "v1.0.0-b1-cpu").unwrap();
        use_version(LLAMA, "v1.1.0-b2-cpu").unwrap();
        assert_eq!(state(LLAMA), State { active: Some("v1.1.0-b2-cpu".into()), previous: vec!["v1.0.0-b1-cpu".into()] });
        assert!(remove(LLAMA, "v1.1.0-b2-cpu").is_err(), "the version in use stays");
        assert_eq!(rollback(LLAMA).unwrap(), "v1.0.0-b1-cpu");
        assert_eq!(installs(LLAMA).first().map(|i| i.folder.clone()).as_deref(), Some("v1.0.0-b1-cpu"));
        remove(LLAMA, "v1.1.0-b2-cpu").unwrap();
        assert_eq!(installs(LLAMA).len(), 1);
        assert!(use_version(LLAMA, "nope").is_err());
        unsafe {
            std::env::remove_var("PO_ENGINES_DIR");
            std::env::remove_var("PO_STRATA_DATA_DIR");
        }
    }

    #[test]
    fn an_archive_entry_leading_outside_is_refused() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("evil.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("../evil.dll", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
        let into = dir.path().join("out");
        assert!(unzip(&archive, &into).unwrap_err().contains("outside"));
        assert!(!dir.path().join("evil.dll").exists());

        let good = dir.path().join("good.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&good).unwrap());
        zip.start_file("sub/a.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"ok").unwrap();
        zip.finish().unwrap();
        unzip(&good, &into).unwrap();
        assert_eq!(std::fs::read_to_string(into.join("sub").join("a.txt")).unwrap(), "ok");
    }

    /// The real certified install, into a temporary folder (network, ~650 MB): `PO_TEST_INSTALL=1`.
    #[tokio::test]
    #[ignore]
    // Held on purpose: the engines folder is this test's alone for its whole run.
    #[allow(clippy::await_holding_lock)]
    async fn the_certified_llama_cpp_installs_and_runs_here() {
        if std::env::var("PO_TEST_INSTALL").is_err() {
            return;
        }
        let _one = ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("PO_ENGINES_DIR", dir.path()) };
        unsafe { std::env::set_var("PO_STRATA_DATA_DIR", dir.path().join("strata-data-of-the-test")) };
        let backend = backend_for(nvidia_driver(), false);
        let plan = plan_llama("ggml-org/llama.cpp", Some("v1.1.0"), backend, &[]).await.unwrap();
        assert_eq!(plan.build, "b12774");
        let installed = install_llama(&plan, &|_, _, _| {}).await.unwrap();
        assert!(installed.active && active_server(LLAMA).is_some());
        unsafe {
            std::env::remove_var("PO_ENGINES_DIR");
            std::env::remove_var("PO_STRATA_DATA_DIR");
        }
    }
}
