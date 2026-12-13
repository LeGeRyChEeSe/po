//! The messages between a phone and a PC.
//!
//! A connection carries one **control stream** (requests from the phone, each answered once,
//! matched by `rid`) and one **feed stream** per session followed (the PC sends the snapshot or
//! the missed events, then the events as they come).

use serde::{Deserialize, Serialize};

use crate::{Conversation, Event};

/// What the phone sends to act on a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Input {
    /// A message, as typed in the terminal.
    Prompt { text: String },
    /// A `/…` command. `quiet`: a setting changed from a screen (the model sheet) that shows by
    /// itself - its report is not added to the conversation.
    Command {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quiet: bool,
    },
    Approve { id: u64, granted: bool },
    /// The answer to a model's question: an option, a free text, or neither (declined).
    Answer {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Stops the turn in progress.
    Interrupt,
    /// Pauses the turn at its next safe point (after the tools of the step in progress): the
    /// agent keeps its turn, to go on with [`Input::Resume`].
    Pause,
    Resume,
    /// Takes a waiting message out of the queue (`index` counts from the oldest).
    Unqueue { index: u32 },
    /// Replaces the text of a waiting message.
    Requeue { index: u32, text: String },
    /// An action on Po Labs, as the terminal's buttons and keys do it: "launch", "later",
    /// "pause", "resume", "take_hand", "stop", "keep", "undo", "adjust" (`text`), "add"
    /// (`text`), "drop" (`id`), "share", "contribution_later", "contribution_delete",
    /// "edit_code" (`id`), "rewrite" (`id`, `text`).
    Labs {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// An action on a job running in the background: "stop".
    Job { action: String, id: String },
    /// The hand back during a pause a script put on the local engine: asked of the script, or
    /// forced once it let the patience run out.
    TakeBack,
}

/// A command's choices, as the terminal's arrow menu offers them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Menu {
    pub title: String,
    pub note: Option<String>,
    pub items: Vec<MenuItem>,
    /// The command line of the menu to go back to, if any.
    pub back: Option<String>,
    /// Built again while it is open: what it shows changes by itself (asked again every second).
    pub live: bool,
    /// Something is under way (a spinner turns).
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuAction {
    /// Runs `command` (a further menu may follow).
    #[default]
    Run,
    /// Runs `command` as it is, to see what it shows.
    Show,
    /// Puts `command` in the input, for the user to finish it.
    Fill,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuItem {
    pub label: String,
    pub detail: String,
    pub action: MenuAction,
    pub command: String,
    pub current: bool,
    /// The menu opened again once the command ran: the user stays where they were.
    pub then: Option<String>,
}

/// A command offered to completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
}

/// A folder where Po has worked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectInfo {
    pub path: String,
    /// The folder's own name, to show.
    pub name: String,
    /// Saved sessions there.
    pub saved: u32,
    /// Open sessions there (terminal or started from a phone).
    pub live: u32,
    /// Last activity, ISO 8601.
    pub last: String,
    /// A model an open session there is loading: the phone shows it before any session is opened.
    pub loading: Option<crate::Loading>,
    /// The colour and the icon the user gave it, by name (`None`: the app's choice).
    pub color: Option<String>,
    pub icon: Option<String>,
    /// The images the user chose for it, on the PC (fetched with [`Request::Image`]).
    pub icon_image: Option<String>,
    pub background: Option<String>,
    /// A folder of another machine (`atlas:/home/alex/bots`): `path` is then its anchor on
    /// the PC, which sessions are opened in.
    pub remote: Option<String>,
}

/// A remote folder as the user describes it: `address` read in Auto mode (`user@host:path`, an
/// `~/.ssh/config` alias, a URI), the other fields overriding what it says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSpecInfo {
    pub address: String,
    /// `auto`, `ssh`, `sftp`, `scp`, `ftp`, `ftps`, `smb`, `webdav`.
    pub protocol: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// The folder there.
    pub path: Option<String>,
    /// A private key file of the PC.
    pub key: Option<String>,
    /// A machine to go through first (an SSH tunnel): `user@host[:port]` or an alias.
    pub jump: Option<String>,
    /// An identity of Po (its id): its user, key and password.
    #[serde(default)]
    pub identity: Option<String>,
}

/// An identity: a user with a key of the keychain and/or a password, under a name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentityInfo {
    pub id: String,
    pub label: String,
    pub user: String,
    pub key: Option<String>,
    pub password: bool,
}

/// What the PC found of an address: read, completed by `~/.ssh/config`, and what the machine
/// answers on its ports (no login tried).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteProbeInfo {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub path: String,
    /// The `~/.ssh/config` alias the address named.
    pub alias: Option<String>,
    pub key: Option<String>,
    pub jump: Option<String>,
    /// The protocols the machine offers, the likeliest first.
    pub protocols: Vec<String>,
    /// Its SSH and FTP greetings.
    pub ssh: Option<String>,
    pub ftp: Option<String>,
    /// The aliases of the PC's `~/.ssh/config`, to pick from.
    pub aliases: Vec<String>,
    /// Why the address could not be read.
    pub error: Option<String>,
}

/// Where connecting to a remote folder stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteState {
    /// `ok`; `key`: a machine never met, its key to accept (`fingerprint`); `changed`: its key
    /// changed, refused; `secret`: a password is needed; `refused`: the password was refused.
    pub status: String,
    pub host: String,
    pub algorithm: String,
    pub fingerprint: String,
    /// The folder there, found (links resolved).
    pub root: Option<String>,
    /// The system there (`Linux aarch64 (Debian GNU/Linux 13)`).
    pub system: Option<String>,
    /// The project added, by its anchor's path.
    pub project: Option<String>,
}

/// An engine of the PC: installed, serving, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineInfo {
    /// `llama.cpp`, `strata`, `ollama`, `lmstudio`, `vllm`, `unsloth`.
    pub kind: String,
    pub name: String,
    /// Where it is installed, when found.
    pub path: Option<String>,
    pub version: Option<String>,
    /// The ports it serves on now.
    pub ports: Vec<u16>,
    /// The models it holds in memory now.
    pub loaded: Vec<String>,
    /// The models it can run (its files, its configurations).
    pub models: Vec<String>,
    /// Po installs, updates and drives it itself.
    pub recommended: bool,
    /// The stable release checked with this release of Po (recommended engines only): "v1.1.0".
    pub certified: Option<String>,
    /// The installed version is that release.
    pub certified_ok: bool,
    /// The latest stable release published (GitHub), when known.
    pub latest: Option<String>,
    /// llama.cpp's newest build published (a nightly, `b13007`), when known.
    pub newest: Option<String>,
    /// The models the engine itself recommends (Strata's README): "Qwen3.8-Flash-Next · ISTA-DASLab:
    /// Q2_0, IQ2_XS, IQ3_XXS, IQ3_S".
    pub suggested: Vec<String>,
    /// The versions Po installed itself, in its own folder (the one in use first).
    pub installs: Vec<EngineInstallInfo>,
    /// Po's own version is used before any other found on the PC.
    pub uses_po: bool,
    /// Po can install this engine itself.
    pub installable: bool,
    /// Po's own install follows the version Po recommends (installed beside it when it changes).
    pub auto_update: bool,
    /// Every version of the engine on this PC, the user's and Po's: the one used is marked, any
    /// other is taken in one touch ([`Request::EngineSelect`]).
    pub versions: Vec<EngineVersionInfo>,
}

/// One install of an engine on the PC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineVersionInfo {
    pub path: String,
    /// What it says of itself (`1.1.0-dev (build 12973, ...)`), when it answers.
    pub version: Option<String>,
    /// Po installed it, in its own folder.
    pub by_po: bool,
    /// The one Po uses now.
    pub active: bool,
}

/// One of a model's settings: its key, and the user's value (none: Po decides).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelSetting {
    pub key: String,
    pub value: Option<String>,
}

/// A model measured on a PC (Po's benchmarks): how fast it reads and writes, how it holds a long
/// context, how right it is - with the engine, its settings and the machine it ran on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchInfo {
    /// Unique: the model, the settings and the date.
    pub id: String,
    /// The model's name (its file, or the engine's name for it).
    pub model: String,
    /// What the run was, in a few words ("IQ3_S, 128k, tout sur les cartes").
    pub label: String,
    pub engine: String,
    pub engine_version: String,
    /// The engine's settings that matter (placement, context, cache, draft).
    pub settings: String,
    pub machine: String,
    /// When it was measured (`2026-12-04 05:40`).
    pub date: String,
    /// Writing speed, median over the run's answers (tokens/s).
    pub write_tps: Option<f64>,
    /// Prompt reading speed, median (tokens/s).
    pub read_tps: Option<f64>,
    /// Long prompts: how fast, and whether facts at its start, middle and end were found.
    pub long: Vec<BenchLong>,
    pub humaneval_ok: Option<u32>,
    pub humaneval_total: Option<u32>,
    pub edit_ok: Option<u32>,
    pub edit_total: Option<u32>,
    pub notes: String,
    /// `po` (measured by Po) or `import` (measured elsewhere, brought in).
    pub source: String,
}

/// An optimization of a model's settings, as it goes: every setting tried, the best so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OptimizeInfo {
    /// The model, by the name its settings are kept under.
    pub model: String,
    /// The name the run was asked under (a session's name for the model, a part of it).
    pub asked: String,
    pub running: bool,
    pub cancelled: bool,
    /// Settings measured, and to measure in all.
    pub done: u32,
    pub total: u32,
    /// The one being measured.
    pub current: Option<String>,
    pub steps: Vec<OptimizeStep>,
    pub elapsed_secs: u64,
    /// Time left, about.
    pub eta_secs: u64,
    /// The context kept, in tokens.
    pub context: u32,
    pub best_label: Option<String>,
    pub best_placement: Option<String>,
    pub best_cache: Option<String>,
    pub best_tuned: String,
    /// Where the best reads pictures (`on`, `cpu`, a card), when the run kept them.
    pub best_vision: Option<String>,
    /// The best setting is now the model's own.
    pub applied: bool,
    /// Measured with the Strata Po installed (its flags), not llama.cpp (cards, cache, flags).
    pub strata: bool,
    /// When it ended, on which machine (cards, memory) and with which engine build: what makes a
    /// kept optimization still true.
    pub date: String,
    pub machine: String,
    pub engine_version: String,
    /// The best setting's speeds.
    pub best_write_tps: Option<f64>,
    pub best_read_tps: Option<f64>,
    /// Kept from an earlier run (not the one in progress).
    pub saved: bool,
    /// Measured on another machine or engine build than this one's now: to be redone.
    pub stale: bool,
    /// Measured on another machine (other cards, memory): shown, never applied here.
    pub other_machine: bool,
    pub error: Option<String>,
    /// How right the best setting answers (Po's short check), and the plainest setting's for
    /// comparison: a faster setting that answers worse is not kept.
    pub best_quality: Option<QualityScore>,
    pub baseline_quality: Option<QualityScore>,
    /// The engine and build it was optimized with, said plainly ("llama.cpp build 12973",
    /// "Strata 0.2.27"); the one Po uses now; the version Po installed that it can go back to
    /// (its folder), when the run's is still there and is not the one used. Read when shown.
    pub engine_label: String,
    pub engine_now: String,
    pub engine_back: Option<String>,
    /// The kept best measured again with the engine used now (after an update), and what it says.
    pub check: Option<EngineCheck>,
}

/// How a right answer check went.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QualityScore {
    pub right: u32,
    pub total: u32,
    /// The questions missed, by name (`needle-end`: a fact of the long text).
    pub missed: Vec<String>,
    /// Words wrong in a paragraph copied after a long text (spelling, accents, a word changed):
    /// what an engine setting that changes the routing damages first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_errors: Option<u32>,
    /// The share of a long written answer's 4-word runs said more than once, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeats: Option<f32>,
}

/// A kept optimization's best setting measured again on another engine build.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineCheck {
    /// The build measured (`llama-server --version`, Strata's release) and said plainly.
    pub engine_version: String,
    pub engine_label: String,
    pub date: String,
    pub write_tps: Option<f64>,
    pub read_tps: Option<f64>,
    pub quality: Option<QualityScore>,
    /// `same`, `faster`, `slower`, `worse` (answers worse), `failed` (did not start).
    pub verdict: String,
    pub error: Option<String>,
}

/// One setting tried.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OptimizeStep {
    pub label: String,
    pub settings: String,
    pub write_tps: Option<f64>,
    pub read_tps: Option<f64>,
    /// It did not start (too big, ...).
    pub error: Option<String>,
    pub best: bool,
    /// Its answers checked (the plainest setting and the last ones in the running).
    pub quality: Option<QualityScore>,
}

/// One long prompt of a benchmark.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchLong {
    pub tokens: u64,
    pub read_tps: f64,
    pub write_tps: f64,
    /// "3/3".
    pub needles: String,
}

/// One check of an engine's health: what was looked at, whether it is right, what was found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthCheck {
    pub label: String,
    pub ok: bool,
    pub detail: String,
    /// What would set it right, when Po can: "install" (the version Po supports, in its own
    /// folder), `use:<folder>` (Po's copy already installed), "support" (ask for this version's
    /// support). None: nothing Po can do there.
    pub fix: Option<String>,
}

/// The Studio: what Po generates, the workflows, the models, ComfyUI's state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioInfo {
    /// ComfyUI is set up on the PC.
    pub set_up: bool,
    pub comfy_dir: String,
    /// Its Python is there: it can start.
    pub comfy_ready: bool,
    /// It answers now.
    pub comfy_running: bool,
    pub gpu: Option<String>,
    pub output_dir: String,
    /// Where its workflows are (a session that makes one works there).
    pub workflows_dir: String,
    pub workflows: Vec<StudioWorkflowInfo>,
    pub models: Vec<StudioModelGroup>,
    /// What was generated, the latest first.
    pub gallery: Vec<StudioItemInfo>,
    /// ComfyUI's extra nodes.
    pub nodes: Vec<String>,
    /// The generation running from the Studio.
    pub job: Option<StudioJobInfo>,
    /// ComfyUI's version, and whether it is the one Po installed.
    pub comfy_version: Option<String>,
    pub comfy_managed: bool,
    /// The ComfyUI versions Po installed (the one used first).
    pub comfy_installs: Vec<EngineInstallInfo>,
    /// Another ComfyUI (the user's own) to go back to.
    pub comfy_outside: Option<String>,
}

/// A private key of Po's keychain, as it can be shown (never the key itself).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub fingerprint: String,
    pub public: String,
    pub encrypted: bool,
    pub added: u64,
}

/// A model a workflow lacks: where it goes, where Po found it (Hugging Face) and its size.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioSourceInfo {
    pub file: String,
    /// Its kind (`vae`, `loras`...) and the folder it goes in.
    pub kind: String,
    pub folder: String,
    /// The repository holding exactly that file, and its path there.
    pub repo: Option<String>,
    pub path: Option<String>,
    pub bytes: u64,
    /// Why it was not found.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioWorkflowInfo {
    pub name: String,
    /// `video`, `image`, `audio`.
    pub kind: String,
    pub needs_image: bool,
    /// It starts from a text, or from an image when one is given.
    pub takes_image: bool,
    pub default: bool,
    /// The model files it names, and those not on the PC.
    pub models: Vec<String>,
    pub missing: Vec<String>,
    /// Its own size, length (frames) and frame rate, when it says.
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frames: Option<u32>,
    pub fps: Option<f32>,
    /// Its own steps and guidance.
    pub steps: Option<u32>,
    pub cfg: Option<f32>,
    /// Each model it names, and the files of the PC that could take its place.
    pub slots: Vec<StudioSlotInfo>,
}

/// A model of a workflow and the files that fit instead (the same kind, the same format).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioSlotInfo {
    pub file: String,
    pub kind: String,
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioModelGroup {
    /// `diffusion_models`, `text_encoders`, `vae`, `loras`…
    pub kind: String,
    pub files: Vec<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioItemInfo {
    pub path: String,
    pub name: String,
    /// `video`, `image`, `audio`.
    pub kind: String,
    pub bytes: u64,
    /// Seconds since 1970.
    pub modified: u64,
    pub prompt: Option<String>,
    pub workflow: Option<String>,
    /// How long it took.
    pub seconds: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioJobInfo {
    pub id: String,
    /// Its last line (`4/6 generating…`).
    pub step: String,
    pub video: Option<String>,
    pub error: Option<String>,
    pub done: bool,
}

/// A Studio generation as it goes, whoever started it (the Studio or a session's `generate`):
/// written by `po studio run` as ComfyUI works, read by the app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioLiveInfo {
    /// Its background job.
    pub job: Option<String>,
    pub workflow: String,
    pub prompt: String,
    /// 1 pausing the local engine, 2 waiting for the card, 3 starting ComfyUI, 4 generating,
    /// 5 freeing ComfyUI's memory, 6 starting the local engine again.
    pub phase: u8,
    /// What ComfyUI makes now: `video` (the workflow's own output) or `sound` (MMAudio's pass).
    pub pass: String,
    /// A sound pass follows the video.
    pub with_sound: bool,
    pub elapsed_secs: u32,
    /// What is left, from the steps' pace and the earlier runs of this workflow; none until
    /// either is known.
    pub eta_secs: Option<u32>,
    /// The workflow's steps, in their order, grouped by what they do.
    pub stages: Vec<StudioStageInfo>,
    /// The node running, by its name in ComfyUI, and its kind (see [`StudioStageInfo::kind`]).
    pub node: Option<String>,
    pub node_kind: Option<String>,
    /// Its progress (a sampler's steps, a decode's tiles); 0 of 0 when it says none.
    pub step: u32,
    pub steps: u32,
    /// The sampler's pace.
    pub secs_per_step: Option<f32>,
    /// Bumps with each new preview image of the generation (0: none yet).
    pub preview: u32,
    pub done: bool,
    pub error: Option<String>,
    /// The file made.
    pub result: Option<String>,
}

/// A stage of the workflow: its nodes of one kind - `load` (models), `text` (the prompt read),
/// `image` (the image read), `latent` (the canvas prepared), `sample` (the generation's steps),
/// `decode` (pixels from the latent), `save`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioStageInfo {
    pub kind: String,
    /// `waiting`, `running`, `done`.
    pub state: String,
    /// Its nodes, and how many are over.
    pub nodes: u32,
    pub finished: u32,
    /// The time it took (or takes so far).
    pub secs: f32,
    /// All over without running: ComfyUI kept their result from before.
    pub cached: bool,
}

/// A model Po recommends for this PC and can download itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelOfferInfo {
    /// The card's id (`qwen3.8-27b`) and its name.
    pub id: String,
    pub name: String,
    /// The quantization advised for this PC, and its size.
    pub quant: String,
    pub bytes: u64,
    /// How it would run here, in the user's words ("fully on the card").
    pub fit: String,
    /// One line about the model.
    pub about: String,
    /// Already on the PC.
    pub installed: bool,
}

/// A GGUF model found on Hugging Face: its repository, its file, its size, where it would run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelFoundInfo {
    pub repo: String,
    pub file: String,
    pub bytes: u64,
    /// "vram", "vram_split", "vram_ram" (estimated).
    pub fit: String,
    /// Already in the models folder.
    pub installed: bool,
}

/// A version of an engine Po installed itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineInstallInfo {
    /// Its folder, which names it: `v1.1.0-b12774-cuda-13.5`.
    pub folder: String,
    pub release: String,
    pub build: String,
    pub backend: String,
    pub bytes: u64,
    pub active: bool,
}

/// A release of an engine, as its makers published it and as Po knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineRelease {
    pub tag: String,
    /// Its day of publication, `2026-12-01`.
    pub date: String,
    /// A pre-release or a nightly build: not called stable by its makers.
    pub prerelease: bool,
    /// The release Po checked (the one it recommends).
    pub checked: bool,
    /// Po installed it already (its folder kept).
    pub installed: bool,
    /// The version used now.
    pub active: bool,
}

/// An install running on the PC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineTaskInfo {
    pub kind: String,
    /// What is installed: `v1.1.0-b12774-cuda-13.5`.
    pub folder: String,
    /// `downloading`, `verifying`, `extracting`, `testing`, `activating`, `done`, `failed`.
    pub stage: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
}

/// A folder of the PC, in the phone's folder picker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaceInfo {
    pub name: String,
    pub path: String,
    /// A file (an image), not a folder.
    pub file: bool,
}

/// A session, open or saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionInfo {
    /// What to follow it by: an open session's key, else `saved:<id>`.
    pub key: String,
    pub live: bool,
    /// Opened from a phone, without a terminal.
    pub headless: bool,
    pub saved_id: Option<String>,
    pub title: String,
    pub project: String,
    pub model: String,
    /// The model as people read it.
    pub model_label: String,
    pub busy: bool,
    /// A model is being loaded for it on the PC: `busy` is false then (no turn has started yet),
    /// so a list needs this to say why the session waits.
    pub loading: bool,
    /// Last activity, ISO 8601.
    pub updated: String,
    pub exchanges: u32,
    /// What it waits for from the user, if anything: answered from a list as from the session.
    pub approval: Option<crate::PendingApproval>,
    pub question: Option<crate::PendingQuestion>,
    /// How fast its model writes while it works (tokens a second, 0 otherwise).
    #[serde(default)]
    pub tok_s: u32,
}

/// Requests of the phone on the control stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// First request of a connection.
    Hello { v: u32, name: String, app: String },
    Projects,
    /// Sessions, of one project or all.
    Sessions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    /// Acts on a session. `id` numbers the phone's inputs: one resent after a reconnection is
    /// recognised and not carried out twice.
    Input { session: String, id: u64, input: Input },
    /// The menu of a command line, if it needs a choice.
    Menu { session: String, line: String },
    Commands { session: String },
    /// Opens a session in `project`, without a terminal, with the model last used there.
    NewSession {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    /// Opens a saved session again (or finds it already open).
    Resume { saved: String },
    /// Tries the change of Po Labs on trial: a session without a terminal, on the change's build,
    /// in a folder of its own; its key. The user's Po is not touched. With `head`, the change of
    /// that name set aside to be tried later.
    LabsTest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// Po Labs on this PC, whatever session is open: its notebook, what it does, and the sessions
    /// to follow ([`LabsOverview`]).
    Labs,
    /// An action on Po Labs from its own screen: the order of the requests changes at once, the
    /// rest goes to the session holding Po Labs, as [`Input::Labs`] (same actions), plus "first",
    /// "hold", "unhold", "move" (`id`, `text` = place from 0), "park" (try the change later),
    /// "parked_resume" / "parked_drop" (`text` = its head).
    LabsAct {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Ends a session opened without a terminal.
    Close { session: String },
    /// A new conversation from part of another: the user's first `users` messages and what
    /// answered them, copied as a saved session of its own (the original is not touched). The
    /// answer is its key, `saved:<id>`, opened like any saved session.
    Fork { session: String, users: u32 },
    /// Adds a folder to the projects: made first with `create` (and a git repository with
    /// `git`), else it must exist.
    ProjectAdd {
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        create: bool,
        #[serde(default)]
        git: bool,
    },
    /// Renames a project, or gives it a colour or an icon (an empty one: the app's choice).
    ProjectEdit {
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        icon: Option<String>,
    },
    /// Takes a project off the list; its folder and sessions stay.
    ProjectRemove { path: String },
    /// Every engine of the PC, installed or serving, with its models.
    Engines,
    /// The models the PC can start, described in full.
    Models,
    /// The model packs of the PC ([`Reply::Packs`]).
    Packs,
    /// How reliable each model has been per kind of task ([`Reply::Reliability`]).
    Reliability,
    /// Creates a pack (`id` empty) or changes one; its models not on the PC (chosen on Hugging
    /// Face) are downloaded once it is saved. Answered with its identifier.
    PackSave { pack: PackInfo },
    /// Removes a pack; its models stay on the PC.
    PackRemove { id: String },
    /// Po installs an engine itself (`llama.cpp`): the version it checked, or the latest stable
    /// one (`latest`). Followed with [`Request::EngineTask`].
    EngineInstall {
        kind: String,
        #[serde(default)]
        latest: bool,
        /// llama.cpp's newest build (a nightly), rather than a release.
        #[serde(default)]
        newest: bool,
        /// This release exactly (one of [`Reply::EngineReleases`]).
        #[serde(default)]
        release: Option<String>,
    },
    /// The releases of an engine its makers published ([`Reply::EngineReleases`]).
    EngineReleases { kind: String },
    /// Where the install of an engine stands ([`Reply::EngineTask`]).
    EngineTask { kind: String },
    /// Po's own install of an engine follows Po's recommended version (`on`) or stays as it is.
    EngineAutoUpdate { kind: String, on: bool },
    /// Uses this install of the engine (`path`, one of [`EngineInfo::versions`]), nothing else
    /// of its settings changed.
    EngineSelect { kind: String, path: String },
    /// Uses a version Po installed (`folder`), or the engine found on the PC again (none).
    EngineUse {
        kind: String,
        #[serde(default)]
        folder: Option<String>,
    },
    /// A model's own settings, as the user set them ([`Reply::ModelSettings`]).
    ModelSettings { model: String },
    /// Sets one of them (`value` empty: back to what Po decides).
    ModelSettingSet { model: String, key: String, value: String },
    /// Where an engine Po did not find is: a folder holding it, or its executable.
    EngineLocate { kind: String, path: String },
    /// Removes a version Po installed (never the one in use).
    EngineRemove { kind: String, folder: String },
    /// GGUF models on Hugging Face matching `query` ([`Reply::ModelFound`]).
    ModelSearch { query: String },
    /// Downloads one file of a Hugging Face repository (a split model whole) into the models folder.
    ModelDownloadFile { repo: String, file: String },
    /// The models Po recommends for this PC and can download ([`Reply::ModelOffers`]).
    ModelOffers,
    /// The Studio: gallery, workflows, models, ComfyUI ([`Reply::Studio`]).
    Studio,
    /// A small JPEG of a generated file (base64 in [`Reply::Done`]).
    StudioThumb { path: String },
    /// A generated file itself, to play it (base64 in [`Reply::Done`], at most [`MAX_UPLOAD`]).
    StudioFile { path: String },
    /// The generation running, as it goes ([`Reply::StudioLive`]), with its preview image when
    /// newer than `preview`.
    StudioLive { preview: u32 },
    /// Generates from the Studio: the image is a file of the PC (`image`) or sent from the phone
    /// (`data`, base64, named `name`).
    StudioGenerate {
        prompt: String,
        #[serde(default)]
        negative: Option<String>,
        #[serde(default)]
        workflow: Option<String>,
        #[serde(default)]
        image: Option<String>,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        /// Its length, in whole seconds.
        #[serde(default)]
        seconds: Option<u32>,
        /// A sound added after it (MMAudio): what is heard, empty for the prompt itself.
        #[serde(default)]
        sound: Option<String>,
        #[serde(default)]
        steps: Option<u32>,
        /// The guidance, as written ("3.5").
        #[serde(default)]
        cfg: Option<String>,
        #[serde(default)]
        seed: Option<u64>,
        #[serde(default)]
        fps: Option<u32>,
        /// Models replaced: (named in the workflow, used instead).
        #[serde(default)]
        models: Vec<(String, String)>,
    },
    /// Adds a sound to a video of the gallery (MMAudio), as a job.
    StudioAddSound {
        path: String,
        #[serde(default)]
        sound: Option<String>,
    },
    /// What a support request for an engine's version would send ([`Reply::SupportDraft`]).
    SupportDraft {
        kind: String,
        #[serde(default)]
        extra: String,
    },
    /// Whether an engine's installed version is the one Po supports, and whether its support was
    /// already asked for on GitHub ([`Reply::SupportStatus`]).
    SupportStatus { kind: String },
    /// An engine's health, checked now ([`Reply::EngineHealth`]).
    EngineHealth { kind: String },
    /// Sends it: a GitHub issue on Po's repository, or a comment on the one already open.
    SupportSend {
        kind: String,
        #[serde(default)]
        extra: String,
    },
    /// The models a workflow lacks, and where Po finds them ([`Reply::StudioSources`]).
    StudioSources { workflow: String },
    /// Downloads them in the background (followed with `EngineTask { kind: "studio-models" }`).
    StudioFetchModels {
        workflow: String,
        /// One file of it from an address the user gives (when Po did not find it).
        #[serde(default)]
        file: Option<String>,
        #[serde(default)]
        url: Option<String>,
    },
    /// Adds a workflow to the Studio (ComfyUI JSON).
    StudioImportWorkflow { name: String, text: String },
    /// Removes a generated file.
    StudioRemove { path: String },
    /// Po installs ComfyUI in its own folder (the latest stable portable build); followed with
    /// [`Request::EngineTask`] kind `comfyui`.
    StudioInstallComfy,
    /// The Studio uses a ComfyUI Po installed (`folder`), or the user's own again (none).
    StudioUseComfy {
        #[serde(default)]
        folder: Option<String>,
    },
    /// Po downloads a recommended model (followed with [`Request::EngineTask`], kind `model`).
    ModelDownload {
        id: String,
        #[serde(default)]
        quant: Option<String>,
    },
    /// Loads a model in the background (the user's default one without `id`): followed in
    /// [`MachineUsage::load`].
    LoadModel {
        #[serde(default)]
        id: Option<String>,
        /// With models already loaded: `beside` keeps them, `replace` stops them first (none: the
        /// model `po load` kept before is stopped, the others are left).
        #[serde(default)]
        mode: Option<String>,
    },
    /// The folders in `path`, or where to start (the user's folders, the drives).
    Browse {
        #[serde(default)]
        path: Option<String>,
        /// The folder's images too, after its subfolders.
        #[serde(default)]
        images: bool,
        /// The files that may be private keys, from `~/.ssh` when no path is given.
        #[serde(default)]
        keys: bool,
    },
    /// Po's keychain ([`Reply::Keys`]).
    Keys,
    /// Adds a private key given as text (from the phone) or as a file of the PC.
    KeyImport {
        #[serde(default)]
        label: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        passphrase: Option<String>,
    },
    KeyRemove { id: String },
    /// Po's identities ([`Reply::Identities`]).
    Identities,
    /// Adds an identity (`id` none) or changes one; `password`: none keeps it, empty forgets it.
    IdentitySave {
        #[serde(default)]
        id: Option<String>,
        label: String,
        user: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        password: Option<String>,
    },
    IdentityRemove { id: String },
    /// A project's icon (`kind` "icon") or background ("background"): sent from the phone (`data`,
    /// base64, named `name`), taken from the PC (`source`), or cleared (neither). The answer says
    /// the size that suits it and the image's own.
    ProjectImage {
        path: String,
        kind: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        source: Option<String>,
    },
    /// Reads an address in Auto mode and asks the machine what it offers.
    RemoteProbe { address: String },
    /// Connects to a remote folder from the PC: `secret` a password or key passphrase (kept in
    /// Windows' Credential Manager, `remember`: across restarts), `trust` the fingerprint of a new
    /// machine the user accepted. `add`: the folder becomes a project (`name`).
    RemoteConnect {
        spec: RemoteSpecInfo,
        #[serde(default)]
        secret: Option<String>,
        #[serde(default)]
        remember: bool,
        #[serde(default)]
        trust: Option<String>,
        #[serde(default)]
        add: bool,
        #[serde(default)]
        name: Option<String>,
    },
    /// The folders of a remote machine in `path` (its home folder without), as [`Reply::Places`].
    RemoteBrowse {
        spec: RemoteSpecInfo,
        #[serde(default)]
        path: Option<String>,
    },
    /// Connects a network share (`\\server\share`) with its user and password; `remember`:
    /// the PC keeps the password.
    ShareConnect {
        path: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        remember: bool,
    },
    /// A file for the session's folder (a photo, a document): base64, at most [`MAX_UPLOAD`]
    /// bytes once decoded. The answer is the `@path` to mention it with.
    Upload { session: String, name: String, data: String },
    /// An image of a session's conversation ([`crate::Item::Image`]), to show it: the answer
    /// is its bytes in base64, at most [`MAX_UPLOAD`].
    Image { session: String, path: String },
    /// Speech to text on the PC, by its local whisper: a 16 kHz mono WAV, base64.
    Transcribe { audio: String },
    /// Forgets a saved session: it goes to the PC's bin of sessions, it is not erased.
    Forget { saved: String },
    /// What the PC is using now: processor, memory, cards, disks.
    Usage,
    /// The models measured on this PC, and the measure running if one is.
    Benches,
    /// Optimizes a model's settings on this PC (in the background: follow it with
    /// [`Request::OptimizeState`]); `context` the one to keep, `full` every kind of setting.
    Optimize {
        model: String,
        context: u32,
        full: bool,
        /// Keep reading pictures: measured with them, where they run tried too.
        #[serde(default)]
        vision: bool,
    },
    OptimizeState,
    /// Keeps the best setting found as the model's own.
    OptimizeApply,
    OptimizeCancel,
    /// The optimization kept for this model on this PC, if one was run (none: never optimized).
    OptimizeSaved { model: String },
    /// Keeps the best setting of the optimization kept for this model as its own.
    OptimizeApplySaved { model: String },
    /// Measures the kept best setting of this model again with the engine build used now (after
    /// an update): its speed and its answers, against the optimization's. Followed with
    /// [`Request::OptimizeState`].
    OptimizeCheck { model: String },
    /// Goes back to the engine version this model was optimized with (still installed by Po).
    OptimizeEngineBack { model: String },
    /// Every optimization kept on this PC.
    Optimizations,
    /// Measures the speed of the local model loaded now (in the background: follow it with
    /// [`Request::Benches`]).
    BenchRun {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// The cockpit in one call: the sessions, Po Labs, the PC's use ([`CockpitInfo`]). With
    /// `since` (the stamp of the last answer), the PC answers once the sessions, Po Labs or a
    /// model's load change - or a few seconds later, for the gauges: the cockpit follows the PC
    /// without three requests every three seconds.
    Cockpit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<String>,
    },
    /// Frees a local model without going through a session. With a port, the model loaded
    /// there (one of several, see [`MachineUsage::models`]); without, everything, as
    /// `po unload` does.
    Unload {
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        model: Option<String>,
    },
    Ping { t: u64 },
    /// A request this PC does not know (sent by a newer phone): answered with an error, the
    /// control stream kept - a frame that failed to decode used to close it with every request in
    /// flight on it.
    #[serde(other)]
    Unknown,
}

/// What the PC is using now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineUsage {
    pub cpu_percent: f32,
    pub ram_used_mib: u64,
    pub ram_total_mib: u64,
    pub gpus: Vec<GpuUsage>,
    pub disks: Vec<DiskUsage>,
    /// The local model loaded on the PC, session or not (a model kept after leaving Po, a
    /// Strata the user started): the first of [`Self::models`], for an older app.
    pub model: Option<String>,
    /// Every model loaded on the PC, whatever serves it.
    pub models: Vec<LoadedModel>,
    /// A model being loaded from the cockpit.
    pub load: Option<LoadProgress>,
    /// The pack started as a model is (its identifier, its name): the new sessions work with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<PackRef>,
    /// A model being started or stopped on the PC right now, by any Po (a session, a pack's
    /// `po load`, a script): shown even with no session open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engines: Option<crate::Loading>,
}

/// A pack named: its identifier and its name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackRef {
    pub id: String,
    pub name: String,
}

/// A model loaded on the PC.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoadedModel {
    pub id: String,
    /// Strata, llama.cpp, Ollama, LM Studio, vLLM.
    pub engine: String,
    pub port: u16,
    /// Po can unload it (Strata, Ollama, the llama.cpp Po started).
    pub unloadable: bool,
    /// Its name as people read it, and its quantization.
    pub label: String,
    pub quant: Option<String>,
    /// The context the server gives it (`/slots`), 0 when it does not say.
    pub context: u32,
    /// It is answering a request now.
    pub busy: bool,
}

/// A model's reliability in one role, as Po saw it on this PC (see `po_agent::reliability`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReliabilityEntry {
    pub model: String,
    /// The role's key (`build`, `test`…).
    pub role: String,
    /// 0 to 100.
    pub score: u32,
    /// `low`, `medium`, `high`.
    pub confidence: String,
    pub runs: u64,
    pub completed: u64,
    pub calls: u64,
    pub faults: u64,
    pub wins: u64,
    pub losses: u64,
    /// The latest runs, oldest first: `true` for a result.
    pub recent: Vec<bool>,
}

/// A model pack: several models chosen together, a default one and a model per role.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackInfo {
    pub id: String,
    pub name: String,
    pub models: Vec<PackModelInfo>,
    /// The model for anything no role names, started first.
    pub default: String,
    /// The roles given a model of their own (the others take the default).
    pub roles: Vec<PackRoleInfo>,
    /// Each role given to the pack's model that did best in it, once seen enough.
    pub auto: bool,
    /// In auto mode, the roles going to another model than the one set, and its score: what Po
    /// sends (ignored when saving).
    pub auto_picks: Vec<PackAutoPick>,
}

/// A role auto mode gives another model than the one set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackAutoPick {
    pub role: String,
    pub model: String,
    pub score: u32,
}

/// A model of a pack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackModelInfo {
    /// Its name on the PC (what `/model` and `po load` take).
    pub id: String,
    /// The Hugging Face repository and file it comes from, when chosen there.
    pub repo: Option<String>,
    pub file: Option<String>,
    /// It is on the PC (downloaded already, or never needed to be).
    pub on_pc: bool,
}

/// A role and the model that takes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PackRoleInfo {
    pub role: String,
    pub model: String,
}

/// A model this PC can start, described in full for the choice: nothing about it is cut.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelChoice {
    /// What `po load` and `/model` take.
    pub id: String,
    /// "Qwen3.8 Flash Next".
    pub label: String,
    pub quant: Option<String>,
    pub variant: Option<String>,
    /// Who quantized or published it: "ISTA-DASLab", "Unsloth".
    pub origin: Option<String>,
    /// Its size as its makers say it: "9B".
    pub params: Option<String>,
    /// `strata`, `llama.cpp`.
    pub engine: String,
    /// The context it was trained for, 0 when unknown.
    pub context: u32,
    pub size_mib: u64,
    /// Po's estimate of whether it fits this PC now.
    pub fits: Option<bool>,
    /// Where it would run, estimated: "vram" (one card), "vram_split" (several cards), "vram_ram"
    /// (part in the PC's memory, slower), "too_big".
    pub fit: Option<String>,
    /// What Po measured of it on this PC (none until it answered here): tokens written and read
    /// a second, the first token's delay, over how many answers, the longest prompt read.
    pub measured_writing: Option<u32>,
    pub measured_reading: Option<u32>,
    pub measured_first_ms: Option<u32>,
    pub measured_answers: u32,
    pub measured_longest: u32,
    /// The best writing speed an optimization kept for it measured on this PC (none: not
    /// optimized here): said when it never answered here yet, rather than an estimate.
    pub optimized_writing: Option<u32>,
    pub file: Option<String>,
    pub loaded: bool,
    /// The user's default model (the one the cockpit starts).
    pub default: bool,
    /// One of the user's favourites.
    pub favorite: bool,
    /// Whether it can start beside the models loaded now, in the cards' memory free now (none
    /// loaded: false, nothing to start beside).
    pub fits_beside: bool,
}

/// A model being loaded from the cockpit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoadProgress {
    pub model: String,
    pub label: String,
    /// What the engine says it does ("loading the weights").
    pub stage: String,
    pub since_ms: u64,
    pub elapsed_ms: u64,
    /// How long it took last time, when Po knows.
    pub expected_ms: Option<u64>,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuUsage {
    pub name: String,
    pub percent: f32,
    pub vram_used_mib: u64,
    pub vram_total_mib: u64,
    pub temperature_c: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiskUsage {
    pub name: String,
    pub free_gib: f32,
    pub total_gib: f32,
}

/// A file sent from the phone, decoded: beyond this it is refused.
pub const MAX_UPLOAD: usize = 10 * 1024 * 1024;

/// The control stream's frames from the phone: a request and its number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub rid: u64,
    #[serde(flatten)]
    pub body: T,
}

/// Answers of the PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "re", rename_all = "snake_case")]
pub enum Reply {
    Welcome { v: u32, pc: String, name: String },
    Projects { projects: Vec<ProjectInfo> },
    /// The models the PC can start ([`Request::Models`]).
    Models { models: Vec<ModelChoice> },
    /// The packs, and the roles a pack's model can take (their keys, in order).
    Packs { packs: Vec<PackInfo>, roles: Vec<String> },
    /// Each model's reliability in each role it was seen in; the roles (keys, in order) and their
    /// names in the user's language.
    Reliability { entries: Vec<ReliabilityEntry>, roles: Vec<String>, role_labels: Vec<String> },
    /// The PC's engines ([`Request::Engines`]), found in `millis` milliseconds.
    Engines { engines: Vec<EngineInfo>, millis: u64 },
    /// Folders of the PC ([`Request::Browse`]), or of a remote machine ([`Request::RemoteBrowse`]).
    Places { places: Vec<PlaceInfo> },
    RemoteProbe { probe: RemoteProbeInfo },
    EngineTask { task: Option<EngineTaskInfo> },
    EngineReleases { releases: Vec<EngineRelease> },
    ModelOffers { offers: Vec<ModelOfferInfo> },
    ModelFound { found: Vec<ModelFoundInfo> },
    SupportDraft { title: String, body: String, repo: String },
    /// The installed version, the one Po supports, whether they are the same, and the issue
    /// already asking for this version's support, if any.
    SupportStatus {
        version: Option<String>,
        checked: Option<String>,
        supported: bool,
        issue: Option<String>,
    },
    EngineHealth { checks: Vec<HealthCheck> },
    ModelSettings { values: Vec<ModelSetting> },
    Keys { keys: Vec<KeyInfo> },
    Identities { identities: Vec<IdentityInfo> },
    /// The key added, or what is needed: `passphrase` (it is encrypted), `wrong` (that
    /// passphrase does not open it).
    KeyImported { key: Option<KeyInfo>, need: Option<String> },
    StudioSources { sources: Vec<StudioSourceInfo> },
    /// The issue (`new`: created, else commented on), or the page and code to connect Po to
    /// GitHub first (`login_url`, `login_code`).
    SupportSent {
        url: Option<String>,
        new: bool,
        login_url: Option<String>,
        login_code: Option<String>,
    },
    Studio { studio: Box<StudioInfo> },
    /// The preview: a JPEG or PNG, base64.
    StudioLive { live: Option<Box<StudioLiveInfo>>, image: Option<String> },
    Remote { state: RemoteState },
    Sessions { sessions: Vec<SessionInfo> },
    Done { text: String },
    Menu { menu: Option<Menu> },
    Commands { commands: Vec<CommandInfo> },
    Usage { usage: MachineUsage },
    Optimize { state: Option<Box<OptimizeInfo>> },
    Optimizations { list: Vec<OptimizeInfo> },
    /// The models measured, the latest first; `running`: what a measure in progress is doing.
    Benches {
        benches: Vec<BenchInfo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        running: Option<String>,
    },
    Cockpit { cockpit: Box<CockpitInfo> },
    /// The session opened (or found): its key, to follow it.
    Session { key: String },
    Labs { labs: Box<LabsOverview> },
    Error { message: String },
    Pong { t: u64 },
}

/// The cockpit of a PC at one moment ([`Request::Cockpit`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CockpitInfo {
    /// What the sessions, Po Labs and the model's load were: given back as `since`, the PC
    /// answers when it is no longer so.
    pub stamp: String,
    pub sessions: Vec<SessionInfo>,
    pub labs: LabsOverview,
    pub usage: MachineUsage,
    /// The Studio's generation running, or the last one for an hour after it ended (its result
    /// opened from there): whatever started it, a session or the Studio.
    pub studio: Option<StudioLiveInfo>,
}

/// Po Labs on a PC, for its own screen on the phone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsOverview {
    /// Po Labs is turned on (`/labs on`).
    pub enabled: bool,
    /// As the session holding it publishes it; read from the notebook when no session holds it
    /// (`state` is then "idle", or "off").
    pub state: crate::LabsState,
    /// The open session holding Po Labs (its key), which carries the actions out.
    pub holder: Option<String>,
    /// That session's project.
    pub project: Option<String>,
    /// Po Labs' own session, to follow live while it works (`labs:<pid>`).
    pub live: Option<String>,
}

/// First frame of a feed stream, from the phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscribe {
    pub session: String,
    /// The run and the last event the phone has, if it had followed this session before.
    #[serde(default)]
    pub epoch: Option<String>,
    #[serde(default)]
    pub since: u64,
    /// The phone knows [`crate::Event::ToolLive`] and passes over the events it does not know. An
    /// app up to 0.1.6 says nothing: one such event would close its feed, again and again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
}

/// Why a feed ends when the session goes on in another Po of the PC (the service follows it there;
/// a phone never sees it).
pub const HANDED_OVER: &str = "handed over";

/// Frames of a feed stream, from the PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "feed", rename_all = "snake_case")]
pub enum Feed {
    /// The whole conversation, as of event `seq` of run `epoch`.
    Snapshot { epoch: String, seq: u64, conversation: Box<Conversation> },
    Event { seq: u64, event: Event },
    /// Nothing more will come: the session is gone, or never was.
    Gone { reason: String },
}
