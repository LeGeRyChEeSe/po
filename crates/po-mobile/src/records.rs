//! What crosses to Kotlin and Swift: flat records, easy to draw.

use po_wire::{Conversation, Item, OutLine, SubagentState, ToolState};

#[derive(Debug, Clone, uniffi::Record)]
pub struct SignIn {
    pub url: String,
    pub code: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PcInfo {
    pub id: String,
    pub name: String,
    /// Unix seconds when it last wrote its entry (the service does so every quarter of an hour).
    pub seen: u64,
    /// Its addresses can be read: it has accepted this phone.
    pub reachable: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PcList {
    pub pcs: Vec<PcInfo>,
    pub ready: bool,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum LinkState {
    Connecting,
    Up { address: String, punched: bool, name: String },
    Down { reason: String },
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum Alert {
    Approval { tool: String, summary: String },
    Question { question: String },
    TurnEnded { title: String, error: Option<String>, last: String },
    /// Something to hear of: the engine paused by a script, a job started or ended.
    Heads { title: String, text: String },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ProjectRec {
    pub path: String,
    pub name: String,
    pub saved: u32,
    pub live: u32,
    pub last: String,
    /// A model an open session there is loading.
    pub loading: Option<LoadingRec>,
    /// The colour and icon the user gave it, by name.
    pub color: Option<String>,
    pub icon: Option<String>,
    /// The images the user chose for it, on the PC.
    pub icon_image: Option<String>,
    pub background: Option<String>,
    /// A folder of another machine (`atlas:/home/alex/bots`).
    pub remote: Option<String>,
}

impl From<po_wire::ProjectInfo> for ProjectRec {
    fn from(p: po_wire::ProjectInfo) -> Self {
        let loading = p.loading.map(LoadingRec::from);
        Self {
            path: p.path,
            name: p.name,
            saved: p.saved,
            live: p.live,
            last: p.last,
            loading,
            color: p.color,
            icon: p.icon,
            icon_image: p.icon_image,
            background: p.background,
            remote: p.remote,
        }
    }
}

/// A remote folder as the user describes it (see [`po_wire::RemoteSpecInfo`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteSpecRec {
    pub address: String,
    pub protocol: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub path: Option<String>,
    pub key: Option<String>,
    pub jump: Option<String>,
    /// An identity of Po (its id).
    pub identity: Option<String>,
}

impl From<RemoteSpecRec> for po_wire::RemoteSpecInfo {
    fn from(r: RemoteSpecRec) -> Self {
        Self { address: r.address, protocol: r.protocol, user: r.user, port: r.port, path: r.path, key: r.key, jump: r.jump, identity: r.identity }
    }
}

/// What the PC found of an address (see [`po_wire::RemoteProbeInfo`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteProbeRec {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub path: String,
    pub alias: Option<String>,
    pub key: Option<String>,
    pub jump: Option<String>,
    pub protocols: Vec<String>,
    pub ssh: Option<String>,
    pub ftp: Option<String>,
    pub aliases: Vec<String>,
    pub error: Option<String>,
}

impl From<po_wire::RemoteProbeInfo> for RemoteProbeRec {
    fn from(p: po_wire::RemoteProbeInfo) -> Self {
        Self {
            host: p.host,
            user: p.user,
            port: p.port,
            path: p.path,
            alias: p.alias,
            key: p.key,
            jump: p.jump,
            protocols: p.protocols,
            ssh: p.ssh,
            ftp: p.ftp,
            aliases: p.aliases,
            error: p.error,
        }
    }
}

/// Where connecting stands (see [`po_wire::RemoteState`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteStateRec {
    pub status: String,
    pub host: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub root: Option<String>,
    pub system: Option<String>,
    pub project: Option<String>,
}

impl From<po_wire::RemoteState> for RemoteStateRec {
    fn from(s: po_wire::RemoteState) -> Self {
        Self { status: s.status, host: s.host, algorithm: s.algorithm, fingerprint: s.fingerprint, root: s.root, system: s.system, project: s.project }
    }
}

/// An engine of the PC, installed or serving.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EngineRec {
    pub kind: String,
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub ports: Vec<u16>,
    pub loaded: Vec<String>,
    pub models: Vec<String>,
    pub recommended: bool,
    /// The stable release checked with this release of Po.
    pub certified: Option<String>,
    /// Whether the installed version is that release.
    pub certified_ok: bool,
    /// The latest stable release published.
    pub latest: Option<String>,
    /// llama.cpp's newest build (a nightly).
    pub newest: Option<String>,
    /// The models the engine itself recommends.
    pub suggested: Vec<String>,
    /// The versions Po installed itself, the one in use first.
    pub installs: Vec<EngineInstallRec>,
    /// Po's own version is used before any other found.
    pub uses_po: bool,
    /// Po can install this engine itself.
    pub installable: bool,
    /// Po's own install follows Po's recommended version.
    pub auto_update: bool,
    /// Every install of the engine on the PC, the one used marked.
    pub versions: Vec<EngineVersionRec>,
}

/// A release of an engine (see [`po_wire::EngineRelease`]).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EngineReleaseRec {
    pub tag: String,
    pub date: String,
    pub prerelease: bool,
    pub checked: bool,
    pub installed: bool,
    pub active: bool,
}

impl From<po_wire::EngineRelease> for EngineReleaseRec {
    fn from(r: po_wire::EngineRelease) -> Self {
        Self { tag: r.tag, date: r.date, prerelease: r.prerelease, checked: r.checked, installed: r.installed, active: r.active }
    }
}

/// One install of an engine on the PC.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EngineVersionRec {
    pub path: String,
    pub version: Option<String>,
    pub by_po: bool,
    pub active: bool,
}

/// A version of an engine Po installed itself.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EngineInstallRec {
    pub folder: String,
    pub release: String,
    pub build: String,
    pub backend: String,
    pub bytes: u64,
    pub active: bool,
}

/// The Studio (see [`po_wire::StudioInfo`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioRec {
    pub set_up: bool,
    pub comfy_dir: String,
    pub comfy_ready: bool,
    pub comfy_running: bool,
    pub gpu: Option<String>,
    pub output_dir: String,
    pub workflows_dir: String,
    pub workflows: Vec<StudioWorkflowRec>,
    pub models: Vec<StudioModelGroupRec>,
    pub gallery: Vec<StudioItemRec>,
    pub nodes: Vec<String>,
    pub job: Option<StudioJobRec>,
    pub comfy_version: Option<String>,
    pub comfy_managed: bool,
    pub comfy_installs: Vec<EngineInstallRec>,
    pub comfy_outside: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioWorkflowRec {
    pub name: String,
    pub kind: String,
    pub needs_image: bool,
    pub takes_image: bool,
    pub default: bool,
    pub models: Vec<String>,
    pub missing: Vec<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frames: Option<u32>,
    pub fps: Option<f32>,
    pub steps: Option<u32>,
    pub cfg: Option<f32>,
    /// Each model it names, and the files of the PC that could take its place.
    pub slots: Vec<StudioSlotRec>,
}

/// A model of a workflow and the files that fit instead.
#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioSlotRec {
    pub file: String,
    pub kind: String,
    pub choices: Vec<String>,
}

/// What the user changes of a workflow for one generation.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct StudioTuningRec {
    pub steps: Option<u32>,
    /// As written ("3.5").
    pub cfg: Option<String>,
    pub seed: Option<u64>,
    pub fps: Option<u32>,
    /// Models replaced.
    pub models: Vec<StudioSwapRec>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioSwapRec {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioModelGroupRec {
    pub kind: String,
    pub files: Vec<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioItemRec {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub bytes: u64,
    pub modified: u64,
    pub prompt: Option<String>,
    pub workflow: Option<String>,
    pub seconds: Option<f32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioJobRec {
    pub id: String,
    pub step: String,
    pub video: Option<String>,
    pub error: Option<String>,
    pub done: bool,
}

/// A Studio generation as it goes (see [`po_wire::StudioLiveInfo`]).
#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioLiveRec {
    pub job: Option<String>,
    pub workflow: String,
    pub prompt: String,
    pub phase: u8,
    pub pass: String,
    pub with_sound: bool,
    pub elapsed_secs: u32,
    pub eta_secs: Option<u32>,
    pub stages: Vec<StudioStageRec>,
    pub node: Option<String>,
    pub node_kind: Option<String>,
    pub step: u32,
    pub steps: u32,
    pub secs_per_step: Option<f32>,
    pub preview: u32,
    pub done: bool,
    pub error: Option<String>,
    pub result: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioStageRec {
    pub kind: String,
    pub state: String,
    pub nodes: u32,
    pub finished: u32,
    pub secs: f32,
    pub cached: bool,
}

/// The generation as it goes, and its preview image when newer than the one the phone has.
#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioLiveReply {
    pub live: Option<StudioLiveRec>,
    pub image: Option<Vec<u8>>,
}

impl From<po_wire::StudioLiveInfo> for StudioLiveRec {
    fn from(l: po_wire::StudioLiveInfo) -> Self {
        Self {
            job: l.job,
            workflow: l.workflow,
            prompt: l.prompt,
            phase: l.phase,
            pass: l.pass,
            with_sound: l.with_sound,
            elapsed_secs: l.elapsed_secs,
            eta_secs: l.eta_secs,
            stages: l.stages.into_iter().map(|s| StudioStageRec { kind: s.kind, state: s.state, nodes: s.nodes, finished: s.finished, secs: s.secs, cached: s.cached }).collect(),
            node: l.node,
            node_kind: l.node_kind,
            step: l.step,
            steps: l.steps,
            secs_per_step: l.secs_per_step,
            preview: l.preview,
            done: l.done,
            error: l.error,
            result: l.result,
        }
    }
}

impl From<po_wire::StudioInfo> for StudioRec {
    fn from(s: po_wire::StudioInfo) -> Self {
        Self {
            set_up: s.set_up,
            comfy_dir: s.comfy_dir,
            comfy_ready: s.comfy_ready,
            comfy_running: s.comfy_running,
            gpu: s.gpu,
            output_dir: s.output_dir,
            workflows_dir: s.workflows_dir,
            workflows: s
                .workflows
                .into_iter()
                .map(|w| StudioWorkflowRec {
                    name: w.name,
                    kind: w.kind,
                    needs_image: w.needs_image,
                    takes_image: w.takes_image,
                    default: w.default,
                    models: w.models,
                    missing: w.missing,
                    width: w.width,
                    height: w.height,
                    frames: w.frames,
                    fps: w.fps,
                    steps: w.steps,
                    cfg: w.cfg,
                    slots: w.slots.into_iter().map(|s| StudioSlotRec { file: s.file, kind: s.kind, choices: s.choices }).collect(),
                })
                .collect(),
            models: s.models.into_iter().map(|g| StudioModelGroupRec { kind: g.kind, files: g.files, bytes: g.bytes }).collect(),
            gallery: s
                .gallery
                .into_iter()
                .map(|i| StudioItemRec { path: i.path, name: i.name, kind: i.kind, bytes: i.bytes, modified: i.modified, prompt: i.prompt, workflow: i.workflow, seconds: i.seconds })
                .collect(),
            nodes: s.nodes,
            job: s.job.map(|j| StudioJobRec { id: j.id, step: j.step, video: j.video, error: j.error, done: j.done }),
            comfy_version: s.comfy_version,
            comfy_managed: s.comfy_managed,
            comfy_installs: s
                .comfy_installs
                .into_iter()
                .map(|i| EngineInstallRec { folder: i.folder, release: i.release, build: i.build, backend: i.backend, bytes: i.bytes, active: i.active })
                .collect(),
            comfy_outside: s.comfy_outside,
        }
    }
}

/// A model a workflow lacks: where it goes, where Po found it and its size (or why not).
#[derive(Debug, Clone, uniffi::Record)]
pub struct StudioSourceRec {
    pub file: String,
    pub kind: String,
    pub folder: String,
    pub repo: Option<String>,
    pub bytes: u64,
    pub error: Option<String>,
}

/// An identity: a user with a key of the keychain and/or a password.
#[derive(Debug, Clone, uniffi::Record)]
pub struct IdentityRec {
    pub id: String,
    pub label: String,
    pub user: String,
    pub key: Option<String>,
    pub password: bool,
}

/// A private key of Po's keychain (never the key itself).
#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyRec {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub fingerprint: String,
    pub public: String,
    pub encrypted: bool,
}

impl From<po_wire::KeyInfo> for KeyRec {
    fn from(k: po_wire::KeyInfo) -> Self {
        Self { id: k.id, label: k.label, kind: k.kind, fingerprint: k.fingerprint, public: k.public, encrypted: k.encrypted }
    }
}

/// A key added, or what is needed (`passphrase`, `wrong`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyImportRec {
    pub key: Option<KeyRec>,
    pub need: Option<String>,
}

/// A GGUF model found on Hugging Face.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ModelFoundRec {
    pub repo: String,
    pub file: String,
    pub bytes: u64,
    pub fit: String,
    pub installed: bool,
}

/// One of a model's settings (none: Po decides).
#[derive(Debug, Clone, uniffi::Record)]
pub struct ModelSettingRec {
    pub key: String,
    pub value: Option<String>,
}

/// One check of an engine's health.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HealthCheckRec {
    pub label: String,
    pub ok: bool,
    pub detail: String,
    /// "install", "use:<folder>", "support", or none.
    pub fix: Option<String>,
}

/// An engine's version against the one Po supports, and the issue already asking for it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SupportStatusRec {
    pub version: Option<String>,
    pub checked: Option<String>,
    pub supported: bool,
    pub issue: Option<String>,
}

/// What a support request would send.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SupportDraftRec {
    pub title: String,
    pub body: String,
    pub repo: String,
}

/// How sending it ended: the issue, or the page and code to connect Po to GitHub first.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SupportSentRec {
    pub url: Option<String>,
    pub new: bool,
    pub login_url: Option<String>,
    pub login_code: Option<String>,
}

/// A model Po recommends for this PC and can download.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ModelOfferRec {
    pub id: String,
    pub name: String,
    pub quant: String,
    pub bytes: u64,
    pub fit: String,
    pub about: String,
    pub installed: bool,
}

impl From<po_wire::ModelOfferInfo> for ModelOfferRec {
    fn from(o: po_wire::ModelOfferInfo) -> Self {
        Self { id: o.id, name: o.name, quant: o.quant, bytes: o.bytes, fit: o.fit, about: o.about, installed: o.installed }
    }
}

/// An install running on the PC.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EngineTaskRec {
    pub kind: String,
    pub folder: String,
    pub stage: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
}

impl From<po_wire::EngineTaskInfo> for EngineTaskRec {
    fn from(t: po_wire::EngineTaskInfo) -> Self {
        Self { kind: t.kind, folder: t.folder, stage: t.stage, done_bytes: t.done_bytes, total_bytes: t.total_bytes, error: t.error }
    }
}

impl From<po_wire::EngineInfo> for EngineRec {
    fn from(e: po_wire::EngineInfo) -> Self {
        Self {
            kind: e.kind,
            name: e.name,
            path: e.path,
            version: e.version,
            ports: e.ports,
            loaded: e.loaded,
            models: e.models,
            recommended: e.recommended,
            certified: e.certified,
            certified_ok: e.certified_ok,
            latest: e.latest,
            newest: e.newest,
            suggested: e.suggested,
            installs: e
                .installs
                .into_iter()
                .map(|i| EngineInstallRec { folder: i.folder, release: i.release, build: i.build, backend: i.backend, bytes: i.bytes, active: i.active })
                .collect(),
            uses_po: e.uses_po,
            installable: e.installable,
            auto_update: e.auto_update,
            versions: e.versions.into_iter().map(|v| EngineVersionRec { path: v.path, version: v.version, by_po: v.by_po, active: v.active }).collect(),
        }
    }
}

/// A folder of the PC, in the folder picker.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaceRec {
    pub name: String,
    pub path: String,
    /// An image file, not a folder.
    pub file: bool,
}

impl From<po_wire::PlaceInfo> for PlaceRec {
    fn from(p: po_wire::PlaceInfo) -> Self {
        Self { name: p.name, path: p.path, file: p.file }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SessionRec {
    pub key: String,
    pub live: bool,
    pub headless: bool,
    pub saved_id: Option<String>,
    pub title: String,
    pub project: String,
    pub model: String,
    /// The model as people read it.
    pub model_label: String,
    pub busy: bool,
    /// A model is being loaded for it on the PC.
    pub loading: bool,
    pub updated: String,
    pub exchanges: u32,
    /// What it waits for from the user.
    pub approval: Option<ApprovalRec>,
    pub question: Option<QuestionRec>,
    /// How fast its model writes while it works (0 otherwise).
    pub tok_s: u32,
}

impl From<po_wire::SessionInfo> for SessionRec {
    fn from(s: po_wire::SessionInfo) -> Self {
        Self {
            key: s.key,
            live: s.live,
            headless: s.headless,
            saved_id: s.saved_id,
            title: s.title,
            project: s.project,
            model: s.model,
            model_label: s.model_label,
            busy: s.busy,
            loading: s.loading,
            updated: s.updated,
            exchanges: s.exchanges,
            tok_s: s.tok_s,
            approval: s.approval.map(|a| ApprovalRec { id: a.id, tool: a.tool, summary: a.summary }),
            question: s.question.map(|q| QuestionRec {
                id: q.id,
                question: q.question,
                options: q.options.into_iter().map(|o| OptionRec { label: o.label, description: o.description, preview: o.preview }).collect(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ItemKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Asked,
    Delegation,
    Notice,
    Warning,
    Output,
    Summary,
    /// An image; `text` is its path on the PC (`AppCore::image` fetches it).
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ToolStatus {
    None,
    Running,
    Done,
    Error,
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LineRec {
    /// plain, warn, dim, section, item, field.
    pub kind: String,
    pub text: String,
    pub detail: String,
}

/// A row of the conversation, flattened: what each kind uses of it is said on each field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ItemRec {
    pub kind: ItemKind,
    /// The text (message, answer, reasoning, notice; a tool's summary; a question).
    pub text: String,
    /// A tool's name, a subagent and its model, the command of a report.
    pub title: String,
    /// A tool's diff, a subagent's task, a question's answer.
    pub detail: String,
    /// What a tool gave back.
    pub output: String,
    pub status: ToolStatus,
    pub streaming: bool,
    /// Characters of reasoning (shown even when the text is not).
    pub chars: u64,
    pub lines: Vec<LineRec>,
    /// A subagent's line: its id, that of its card among the conversation's subagents (empty
    /// when unknown, from an older Po).
    pub card: String,
}

impl ItemRec {
    fn new(kind: ItemKind, text: String) -> Self {
        Self { kind, text, title: String::new(), detail: String::new(), output: String::new(), status: ToolStatus::None, streaming: false, chars: 0, lines: Vec::new(), card: String::new() }
    }
}

impl From<&Item> for ItemRec {
    fn from(item: &Item) -> Self {
        match item {
            // A message whose turn failed: its error in `detail`, its status Error.
            Item::User { text, failed } => Self {
                chars: text.chars().count() as u64,
                detail: failed.clone().unwrap_or_default(),
                status: if failed.is_some() { ToolStatus::Error } else { ToolStatus::Done },
                ..Self::new(ItemKind::User, text.clone())
            },
            Item::Assistant { text, streaming } => Self { streaming: *streaming, chars: text.chars().count() as u64, ..Self::new(ItemKind::Assistant, text.clone()) },
            Item::Thinking { text, chars, streaming } => Self { streaming: *streaming, chars: if *chars > 0 { *chars as u64 } else { text.chars().count() as u64 }, ..Self::new(ItemKind::Thinking, text.clone()) },
            Item::Tool { name, summary, state, diff, output } => {
                let tool_chars = name.chars().count()
                    + summary.chars().count()
                    + diff.as_ref().map(|d| d.chars().count()).unwrap_or(0)
                    + output.chars().count();
                Self {
                    title: name.clone(),
                    detail: diff.clone().unwrap_or_default(),
                    output: output.clone(),
                    status: match state {
                        ToolState::Running => ToolStatus::Running,
                        ToolState::Done => ToolStatus::Done,
                        ToolState::Error => ToolStatus::Error,
                        ToolState::Denied => ToolStatus::Denied,
                    },
                    streaming: *state == ToolState::Running,
                    chars: tool_chars as u64,
                    ..Self::new(ItemKind::Tool, summary.clone())
                }
            },
            Item::Asked { question, answer } => Self { detail: answer.clone(), ..Self::new(ItemKind::Asked, question.clone()) },
            Item::Delegation { agent, model, task, background, card } => Self {
                card: card.clone(),
                title: if model.is_empty() { agent.clone() } else { format!("{agent} · {model}") },
                detail: task.clone(),
                streaming: *background,
                ..Self::new(ItemKind::Delegation, agent.clone())
            },
            Item::Notice { text, warn } => Self::new(if *warn { ItemKind::Warning } else { ItemKind::Notice }, text.clone()),
            Item::Output { command, lines } => Self {
                title: command.clone(),
                lines: lines
                    .iter()
                    .map(|l| {
                        let (kind, text, detail) = match l {
                            OutLine::Plain { text } => ("plain", text.clone(), String::new()),
                            OutLine::Warn { text } => ("warn", text.clone(), String::new()),
                            OutLine::Dim { text } => ("dim", text.clone(), String::new()),
                            OutLine::Section { text } => ("section", text.clone(), String::new()),
                            OutLine::Item { name, detail } => ("item", name.clone(), detail.clone()),
                            OutLine::Field { key, value } => ("field", key.clone(), value.clone()),
                        };
                        LineRec { kind: kind.into(), text, detail }
                    })
                    .collect(),
                ..Self::new(ItemKind::Output, command.clone())
            },
            Item::Summary { text } => Self::new(ItemKind::Summary, text.clone()),
            // Made by the Studio: `title` says so, and a touch opens it there.
            Item::Image { path, generated } => Self { title: if *generated { "studio".into() } else { String::new() }, ..Self::new(ItemKind::Image, path.clone()) },
        }
    }
}

/// A model the session is waiting for: a server is loading on the PC.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct LoadingRec {
    pub model: String,
    /// What the loading is doing, already in the language the PC speaks.
    pub stage: String,
    /// When it started, epoch milliseconds: the app counts the seconds itself.
    pub since_ms: u64,
    /// The model is being stopped, not loaded.
    pub stopping: bool,
}

impl From<po_wire::Loading> for LoadingRec {
    fn from(l: po_wire::Loading) -> Self {
        Self { model: l.model, stage: l.stage, since_ms: l.since_ms, stopping: l.stopping }
    }
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct StatusRec {
    pub title: String,
    pub model: String,
    /// The model as people read it.
    pub model_label: String,
    pub pinned: Option<String>,
    /// The model pack the session uses, if any.
    pub pack: Option<String>,
    pub models: Vec<String>,
    pub work_mode: String,
    pub effort: Option<String>,
    pub context_used: u32,
    pub context_window: u32,
    pub queued: u32,
    /// The messages waiting, oldest first.
    pub queue: Vec<String>,
    /// The turn is paused, waiting to go on.
    pub paused: bool,
    pub labs: bool,
    pub workspace: String,
    /// What serves the model.
    pub engine: String,
    pub generation_tok_s: f32,
    pub prefill_tok_s: f32,
    /// A screen the session opened by itself and that waits for a choice (`/setup`): opened on
    /// the phone too, once.
    pub offer: Option<String>,
    /// A model is loading on the PC: shown while it loads, `None` when nothing is.
    pub loading: Option<LoadingRec>,
    /// Which GPU / card the model runs on (e.g. "GPU 0 (RTX 3090)", "Strata", "CPU").
    pub placement: Option<String>,
    pub branch: Option<String>,
    pub git_added: u32,
    pub git_removed: u32,
    pub context_tools: u32,
    pub context_thinking: u32,
    pub context_assistant: u32,
    pub context_user: u32,
    pub context_system: u32,
    pub context_warning: Option<String>,
    pub loop_warning: Option<String>,
    pub instant_tok_s: f32,
    pub last_prefill_tok_s: f32,
    pub model_vram_mib: Option<u64>,
    pub model_ram_mib: Option<u64>,
    pub model_gpu_name: Option<String>,
    pub dynamic_action: Option<String>,
    pub subagent_parallel: u32,
    /// The local model is in memory on the PC (`None`: a cloud model).
    pub model_loaded: Option<bool>,
    /// Models other than the session's at work right now (a subagent's), by their names.
    pub working_models: Vec<String>,
    pub secondary_candidates: Vec<SecondaryModelRec>,
    /// The task goals and where each stands ("pending", "met", "failed").
    pub goals: Vec<GoalRec>,
    /// Po Labs and its notebook (`None`: off in this session).
    pub labs_state: Option<LabsRec>,
    /// The jobs Po started in the background (see `po_wire::JobRec`).
    pub jobs: Vec<JobRec>,
    /// A pause a script put on the local engine (see `po_wire::HoldRec`).
    pub hold: Option<HoldRec>,
    /// A task other models may replay (`/replay`), while it stands.
    pub replay: Option<ReplayRec>,
}

/// A job running detached from Po.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct JobRec {
    pub id: String,
    pub label: String,
    /// "running", "done", "failed", "ended", "stopped".
    pub state: String,
    pub code: Option<i32>,
    pub age: String,
    pub command: String,
    /// The last lines of its output.
    pub tail: String,
}

/// A task that may be replayed by other models (see `po_wire::ReplayInfo`).
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct ReplayRec {
    pub hint: String,
    pub role: String,
    pub model: String,
    pub accepted: bool,
    pub picked: Vec<String>,
    /// `open`, `running` or `comparing`.
    pub stage: String,
}

/// The local engine stopped on purpose by a script, and where the hand back stands.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct HoldRec {
    pub reason: String,
    pub since_secs: u64,
    pub take_back: bool,
    pub may_force: bool,
}

/// Po Labs on a PC, for its own screen (see `po_wire::LabsOverview`).
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsOverviewRec {
    pub enabled: bool,
    pub state: LabsRec,
    /// The open session holding Po Labs.
    pub holder: Option<String>,
    pub project: Option<String>,
    /// Po Labs' own session to follow live (`labs:<pid>`).
    pub live: Option<String>,
}

impl From<&po_wire::LabsOverview> for LabsOverviewRec {
    fn from(o: &po_wire::LabsOverview) -> Self {
        Self { enabled: o.enabled, state: LabsRec::from(&o.state), holder: o.holder.clone(), project: o.project.clone(), live: o.live.clone() }
    }
}

/// Po Labs as the terminal shows it (see `po_wire::LabsState`).
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsRec {
    /// "idle", "working", "front", "paused", "busy", "elsewhere".
    pub state: String,
    pub task: Option<String>,
    pub activity: Option<String>,
    /// "requests", "adjust", "verdict", "draft", "share"; `None`: nothing proposed.
    pub ask: Option<String>,
    pub elsewhere: Option<String>,
    /// Still to do, in the user's order.
    pub requests: Vec<LabsRequestRec>,
    /// Already worked on, newest first.
    pub history: Vec<LabsRequestRec>,
    /// The request worked on now.
    pub current: Option<u32>,
    /// The Po Labs session working on it (saved session id).
    pub session: Option<String>,
    /// Changes whose test was put off.
    pub parked: Vec<LabsParkedRec>,
    pub trial: Option<LabsTrialRec>,
    pub review: Vec<LabsContributionRec>,
    pub done: u32,
    /// Why its last run alongside failed, while it rests.
    pub failed: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsRequestRec {
    pub id: u32,
    pub summary: String,
    pub kind: String,
    pub core: bool,
    pub date: String,
    /// "pending", "held", "trial", "later", "done", "dropped", "refused".
    pub status: String,
    /// Sessions that worked on it, oldest first.
    pub sessions: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsParkedRec {
    pub head: String,
    pub ids: Vec<u32>,
    pub summary: String,
    pub date: String,
    pub test_plan: String,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsTrialRec {
    pub ids: Vec<u32>,
    pub summary: String,
    pub awaiting_verdict: bool,
    pub revisions: Vec<String>,
    pub test_plan: String,
    /// It can wait to be tried later.
    pub can_wait: bool,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct LabsContributionRec {
    pub id: u32,
    pub title: String,
    pub user_summary: String,
    pub category: String,
    pub core: bool,
}

impl From<&po_wire::LabsRequest> for LabsRequestRec {
    fn from(r: &po_wire::LabsRequest) -> Self {
        Self {
            id: r.id,
            summary: r.summary.clone(),
            kind: r.kind.clone(),
            core: r.core,
            date: r.date.clone(),
            status: r.status.clone(),
            sessions: r.sessions.clone(),
        }
    }
}

impl From<&po_wire::LabsState> for LabsRec {
    fn from(l: &po_wire::LabsState) -> Self {
        Self {
            state: l.state.clone(),
            task: l.task.clone(),
            activity: l.activity.clone(),
            ask: l.ask.clone(),
            elsewhere: l.elsewhere.clone(),
            requests: l.requests.iter().map(LabsRequestRec::from).collect(),
            history: l.history.iter().map(LabsRequestRec::from).collect(),
            current: l.current,
            session: l.session.clone(),
            parked: l
                .parked
                .iter()
                .map(|p| LabsParkedRec {
                    head: p.head.clone(),
                    ids: p.ids.clone(),
                    summary: p.summary.clone(),
                    date: p.date.clone(),
                    test_plan: p.test_plan.clone(),
                })
                .collect(),
            trial: l.trial.as_ref().map(|t| LabsTrialRec {
                ids: t.ids.clone(),
                summary: t.summary.clone(),
                awaiting_verdict: t.awaiting_verdict,
                revisions: t.revisions.clone(),
                test_plan: t.test_plan.clone(),
                can_wait: t.can_wait,
            }),
            review: l
                .review
                .iter()
                .map(|c| LabsContributionRec {
                    id: c.id,
                    title: c.title.clone(),
                    user_summary: c.user_summary.clone(),
                    category: c.category.clone(),
                    core: c.core,
                })
                .collect(),
            done: l.done,
            failed: l.failed.clone(),
        }
    }
}

/// One task goal and its state, for the phone.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GoalRec {
    pub text: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SecondaryModelRec {
    pub name: String,
    pub target_gpu: String,
    pub recommended_context: u32,
    pub max_safe_context: u32,
    pub estimated_vram_mib: u64,
    pub fits_entirely_in_vram: bool,
    pub temperature: f32,
}

/// An optimization of a model's settings, as it goes (see `po_wire::OptimizeInfo`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct OptimizeRec {
    pub model: String,
    pub asked: String,
    pub running: bool,
    pub cancelled: bool,
    pub done: u32,
    pub total: u32,
    pub current: Option<String>,
    pub steps: Vec<OptimizeStepRec>,
    pub elapsed_secs: u64,
    pub eta_secs: u64,
    pub context: u32,
    pub best_label: Option<String>,
    pub applied: bool,
    pub error: Option<String>,
    pub strata: bool,
    pub date: String,
    pub engine_version: String,
    pub best_write_tps: Option<f64>,
    pub best_read_tps: Option<f64>,
    /// Kept from an earlier run; `stale`: measured on other hardware or engine build.
    pub saved: bool,
    pub stale: bool,
    pub other_machine: bool,
    /// Right answers of Po's short check ("11/12"): the best setting's, the plain one's.
    pub best_quality: Option<String>,
    pub baseline_quality: Option<String>,
    /// The engine build it was optimized with, the one used now, the folder to go back to.
    pub engine_label: String,
    pub engine_now: String,
    pub engine_back: Option<String>,
    pub check: Option<EngineCheckRec>,
}

/// The kept best measured again on another engine build.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EngineCheckRec {
    pub engine_label: String,
    pub date: String,
    pub write_tps: Option<f64>,
    pub read_tps: Option<f64>,
    pub quality: Option<String>,
    /// `same`, `faster`, `slower`, `worse`, `failed`.
    pub verdict: String,
    pub error: Option<String>,
}

/// "11/12", the questions missed after it.
fn quality_text(q: &po_wire::QualityScore) -> String {
    if q.missed.is_empty() { format!("{}/{}", q.right, q.total) } else { format!("{}/{} ({})", q.right, q.total, q.missed.join(", ")) }
}

/// One setting tried.
#[derive(Debug, Clone, uniffi::Record)]
pub struct OptimizeStepRec {
    pub label: String,
    pub settings: String,
    pub write_tps: Option<f64>,
    pub read_tps: Option<f64>,
    pub error: Option<String>,
    pub best: bool,
    pub quality: Option<String>,
}

impl From<po_wire::OptimizeInfo> for OptimizeRec {
    fn from(o: po_wire::OptimizeInfo) -> Self {
        Self {
            model: o.model,
            asked: o.asked,
            running: o.running,
            cancelled: o.cancelled,
            done: o.done,
            total: o.total,
            current: o.current,
            steps: o.steps.into_iter().map(|s| OptimizeStepRec { label: s.label, settings: s.settings, write_tps: s.write_tps, read_tps: s.read_tps, error: s.error, best: s.best, quality: s.quality.as_ref().map(quality_text) }).collect(),
            elapsed_secs: o.elapsed_secs,
            eta_secs: o.eta_secs,
            context: o.context,
            best_label: o.best_label,
            applied: o.applied,
            error: o.error,
            strata: o.strata,
            date: o.date,
            engine_version: o.engine_version,
            best_write_tps: o.best_write_tps,
            best_read_tps: o.best_read_tps,
            saved: o.saved,
            stale: o.stale,
            other_machine: o.other_machine,
            best_quality: o.best_quality.as_ref().map(quality_text),
            baseline_quality: o.baseline_quality.as_ref().map(quality_text),
            engine_label: o.engine_label,
            engine_now: o.engine_now,
            engine_back: o.engine_back,
            check: o.check.map(|c| EngineCheckRec { engine_label: c.engine_label, date: c.date, write_tps: c.write_tps, read_tps: c.read_tps, quality: c.quality.as_ref().map(quality_text), verdict: c.verdict, error: c.error }),
        }
    }
}

/// A model measured on the PC (see `po_wire::BenchInfo`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct BenchRec {
    pub id: String,
    pub model: String,
    pub label: String,
    pub engine: String,
    pub engine_version: String,
    pub settings: String,
    pub machine: String,
    pub date: String,
    pub write_tps: Option<f64>,
    pub read_tps: Option<f64>,
    pub long: Vec<BenchLongRec>,
    pub humaneval_ok: Option<u32>,
    pub humaneval_total: Option<u32>,
    pub edit_ok: Option<u32>,
    pub edit_total: Option<u32>,
    pub notes: String,
    pub source: String,
}

/// One long prompt of a measure.
#[derive(Debug, Clone, uniffi::Record)]
pub struct BenchLongRec {
    pub tokens: u64,
    pub read_tps: f64,
    pub write_tps: f64,
    pub needles: String,
}

/// The measures of a PC, and the one running.
#[derive(Debug, Clone, uniffi::Record)]
pub struct BenchesRec {
    pub benches: Vec<BenchRec>,
    pub running: Option<String>,
}

impl From<po_wire::BenchInfo> for BenchRec {
    fn from(b: po_wire::BenchInfo) -> Self {
        Self {
            id: b.id,
            model: b.model,
            label: b.label,
            engine: b.engine,
            engine_version: b.engine_version,
            settings: b.settings,
            machine: b.machine,
            date: b.date,
            write_tps: b.write_tps,
            read_tps: b.read_tps,
            long: b.long.into_iter().map(|l| BenchLongRec { tokens: l.tokens, read_tps: l.read_tps, write_tps: l.write_tps, needles: l.needles }).collect(),
            humaneval_ok: b.humaneval_ok,
            humaneval_total: b.humaneval_total,
            edit_ok: b.edit_ok,
            edit_total: b.edit_total,
            notes: b.notes,
            source: b.source,
        }
    }
}

/// The cockpit of a PC at one moment (see `po_wire::CockpitInfo`): give its stamp back to wait
/// for the next change.
#[derive(Debug, Clone, uniffi::Record)]
pub struct CockpitRec {
    pub stamp: String,
    pub sessions: Vec<SessionRec>,
    pub labs: LabsOverviewRec,
    pub usage: UsageRec,
    /// The Studio's generation running, or the last one for an hour after it ended.
    pub studio: Option<StudioLiveRec>,
}

impl From<po_wire::CockpitInfo> for CockpitRec {
    fn from(c: po_wire::CockpitInfo) -> Self {
        Self {
            labs: LabsOverviewRec::from(&c.labs),
            stamp: c.stamp,
            sessions: c.sessions.into_iter().map(SessionRec::from).collect(),
            usage: c.usage.into(),
            studio: c.studio.map(StudioLiveRec::from),
        }
    }
}

/// What the PC is using now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UsageRec {
    pub cpu_percent: f32,
    pub ram_used_mib: u64,
    pub ram_total_mib: u64,
    pub gpus: Vec<GpuRec>,
    pub disks: Vec<DiskRec>,
    pub model: Option<String>,
    /// Every model loaded on the PC.
    pub models: Vec<LoadedModelRec>,
    /// A model being loaded from the cockpit.
    pub load: Option<LoadProgressRec>,
    /// The pack started as a model is: the new sessions work with it.
    pub pack_id: Option<String>,
    pub pack_name: Option<String>,
    /// A model being started or stopped on the PC right now, by any Po.
    pub engines: Option<LoadingRec>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LoadedModelRec {
    pub id: String,
    pub engine: String,
    pub port: u16,
    pub unloadable: bool,
    /// Its name as people read it, and its quantization.
    pub label: String,
    pub quant: Option<String>,
    /// The context the server gives it, 0 when unknown.
    pub context: u32,
    /// It answers a request now.
    pub busy: bool,
}

/// A model being loaded from the cockpit.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LoadProgressRec {
    pub model: String,
    pub label: String,
    pub stage: String,
    pub elapsed_ms: u64,
    pub expected_ms: Option<u64>,
    pub done: bool,
    pub error: Option<String>,
}

/// A model pack of the PC: several models chosen together, a default one and a model per role.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PackRec {
    /// Empty for a pack to create.
    pub id: String,
    pub name: String,
    pub models: Vec<PackModelRec>,
    pub default: String,
    /// The roles given a model of their own; the others take the default.
    pub roles: Vec<PackRoleRec>,
    /// Each role given to the pack's model that did best in it, once seen enough.
    pub auto: bool,
    /// In auto mode, the roles going to another model than the one set (from the PC only).
    pub auto_picks: Vec<PackAutoPickRec>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PackAutoPickRec {
    pub role: String,
    pub model: String,
    pub score: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PackModelRec {
    pub id: String,
    /// The Hugging Face repository and file, for a model to download.
    pub repo: Option<String>,
    pub file: Option<String>,
    pub on_pc: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PackRoleRec {
    /// "plan", "build", "review", "explore", "test", "summarize".
    pub role: String,
    pub model: String,
}

/// A model's reliability in one role, as Po saw it on the PC.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReliabilityRec {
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

/// Every model's reliability per role, best first in each; the roles (keys, in order) and their
/// names in the PC's language.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReliabilityBookRec {
    pub entries: Vec<ReliabilityRec>,
    pub roles: Vec<String>,
    pub role_labels: Vec<String>,
}

impl From<po_wire::ReliabilityEntry> for ReliabilityRec {
    fn from(e: po_wire::ReliabilityEntry) -> Self {
        Self {
            model: e.model,
            role: e.role,
            score: e.score,
            confidence: e.confidence,
            runs: e.runs,
            completed: e.completed,
            calls: e.calls,
            faults: e.faults,
            wins: e.wins,
            losses: e.losses,
            recent: e.recent,
        }
    }
}

/// The packs, and the roles a model can take (their keys, in order).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PacksRec {
    pub packs: Vec<PackRec>,
    pub roles: Vec<String>,
}

impl From<po_wire::PackInfo> for PackRec {
    fn from(p: po_wire::PackInfo) -> Self {
        Self {
            id: p.id,
            name: p.name,
            models: p.models.into_iter().map(|m| PackModelRec { id: m.id, repo: m.repo, file: m.file, on_pc: m.on_pc }).collect(),
            default: p.default,
            roles: p.roles.into_iter().map(|r| PackRoleRec { role: r.role, model: r.model }).collect(),
            auto: p.auto,
            auto_picks: p.auto_picks.into_iter().map(|a| PackAutoPickRec { role: a.role, model: a.model, score: a.score }).collect(),
        }
    }
}

impl From<PackRec> for po_wire::PackInfo {
    fn from(p: PackRec) -> Self {
        Self {
            id: p.id,
            name: p.name,
            models: p.models.into_iter().map(|m| po_wire::PackModelInfo { id: m.id, repo: m.repo, file: m.file, on_pc: m.on_pc }).collect(),
            default: p.default,
            roles: p.roles.into_iter().map(|r| po_wire::PackRoleInfo { role: r.role, model: r.model }).collect(),
            auto: p.auto,
            auto_picks: Vec::new(),
        }
    }
}

/// A model the PC can start, described in full.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelChoiceRec {
    pub id: String,
    pub label: String,
    pub quant: Option<String>,
    pub variant: Option<String>,
    pub origin: Option<String>,
    pub params: Option<String>,
    pub engine: String,
    pub context: u32,
    pub size_mib: u64,
    pub fits: Option<bool>,
    /// Where it would run, estimated: "vram", "vram_split", "vram_ram", "too_big".
    pub fit: Option<String>,
    /// Measured on this PC (none until it answered here).
    pub measured_writing: Option<u32>,
    pub measured_reading: Option<u32>,
    pub measured_first_ms: Option<u32>,
    pub measured_answers: u32,
    pub measured_longest: u32,
    pub optimized_writing: Option<u32>,
    pub file: Option<String>,
    pub loaded: bool,
    pub default: bool,
    pub favorite: bool,
    /// Whether it can start beside the models loaded now (the cards' memory free now).
    pub fits_beside: bool,
}

impl From<po_wire::ModelChoice> for ModelChoiceRec {
    fn from(m: po_wire::ModelChoice) -> Self {
        Self {
            id: m.id,
            label: m.label,
            quant: m.quant,
            variant: m.variant,
            origin: m.origin,
            params: m.params,
            engine: m.engine,
            context: m.context,
            size_mib: m.size_mib,
            fits: m.fits,
            fit: m.fit,
            measured_writing: m.measured_writing,
            measured_reading: m.measured_reading,
            measured_first_ms: m.measured_first_ms,
            measured_answers: m.measured_answers,
            measured_longest: m.measured_longest,
            optimized_writing: m.optimized_writing,
            file: m.file,
            loaded: m.loaded,
            default: m.default,
            favorite: m.favorite,
            fits_beside: m.fits_beside,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GpuRec {
    pub name: String,
    pub percent: f32,
    pub vram_used_mib: u64,
    pub vram_total_mib: u64,
    pub temperature_c: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DiskRec {
    pub name: String,
    pub free_gib: f32,
    pub total_gib: f32,
}

impl From<po_wire::MachineUsage> for UsageRec {
    fn from(u: po_wire::MachineUsage) -> Self {
        Self {
            cpu_percent: u.cpu_percent,
            ram_used_mib: u.ram_used_mib,
            ram_total_mib: u.ram_total_mib,
            gpus: u
                .gpus
                .into_iter()
                .map(|g| GpuRec { name: g.name, percent: g.percent, vram_used_mib: g.vram_used_mib, vram_total_mib: g.vram_total_mib, temperature_c: g.temperature_c })
                .collect(),
            disks: u.disks.into_iter().map(|d| DiskRec { name: d.name, free_gib: d.free_gib, total_gib: d.total_gib }).collect(),
            model: u.model,
            models: u
                .models
                .into_iter()
                .map(|m| LoadedModelRec { id: m.id, engine: m.engine, port: m.port, unloadable: m.unloadable, label: m.label, quant: m.quant, context: m.context, busy: m.busy })
                .collect(),
            load: u.load.map(|l| LoadProgressRec { model: l.model, label: l.label, stage: l.stage, elapsed_ms: l.elapsed_ms, expected_ms: l.expected_ms, done: l.done, error: l.error }),
            pack_id: u.pack.as_ref().map(|p| p.id.clone()),
            pack_name: u.pack.map(|p| p.name),
            engines: u.engines.map(LoadingRec::from),
        }
    }
}

/// A subagent of the session, and its conversation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SubagentRec {
    pub id: String,
    pub agent: String,
    pub model: String,
    pub task: String,
    pub background: bool,
    /// running, paused, done, failed.
    pub state: String,
    /// What it says it is doing.
    pub progress: String,
    pub items: Vec<ItemRec>,
}

impl From<&po_wire::Subagent> for SubagentRec {
    fn from(s: &po_wire::Subagent) -> Self {
        Self {
            id: s.id.clone(),
            agent: s.agent.clone(),
            model: s.model.clone(),
            task: s.task.clone(),
            background: s.background,
            state: match s.state {
                SubagentState::Running => "running",
                SubagentState::Paused => "paused",
                SubagentState::Done => "done",
                SubagentState::Failed => "failed",
            }
            .into(),
            progress: s.progress.clone().unwrap_or_default(),
            items: s.items.iter().map(ItemRec::from).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalRec {
    pub id: u64,
    pub tool: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OptionRec {
    pub label: String,
    pub description: String,
    /// What it shows when looked at closer: the results a replay compares, a code excerpt.
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuestionRec {
    pub id: u64,
    pub question: String,
    pub options: Vec<OptionRec>,
}

/// A session's change: the rows from `from` to the end (those before are unchanged), and the
/// rest of its state.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionUpdate {
    pub from: u32,
    pub total: u32,
    pub items: Vec<ItemRec>,
    pub status: StatusRec,
    pub busy: bool,
    pub approval: Option<ApprovalRec>,
    pub question: Option<QuestionRec>,
    pub closed: bool,
    /// The subagents, when they changed (`None`: as before).
    pub subagents: Option<Vec<SubagentRec>>,
}

impl SessionUpdate {
    pub fn from_conversation(c: &Conversation, from: usize, subagents: bool) -> Self {
        let from = from.min(c.items.len());
        let s = &c.status;
        Self {
            from: from as u32,
            total: c.items.len() as u32,
            items: c.items[from..].iter().map(ItemRec::from).collect(),
            status: StatusRec {
                title: s.title.clone().unwrap_or_default(),
                model: s.model.clone(),
                model_label: s.model_label.clone(),
                pinned: s.pinned.clone(),
                pack: s.pack.clone(),
                models: s.models.clone(),
                work_mode: s.work_mode.clone(),
                effort: s.effort.clone(),
                context_used: s.context_used,
                context_window: s.context_window,
                queued: s.queued as u32,
                queue: s.queue.clone(),
                paused: s.paused,
                labs: s.labs,
                workspace: s.workspace.clone(),
                engine: s.engine.clone(),
                generation_tok_s: s.generation_tok_s,
                prefill_tok_s: s.prefill_tok_s,
                offer: s.offer.clone(),
                loading: s.loading.clone().map(LoadingRec::from),
                placement: s.placement.clone(),
                branch: s.branch.clone(),
                git_added: s.git_added as u32,
                git_removed: s.git_removed as u32,
                context_tools: s.context_tools,
                context_thinking: s.context_thinking,
                context_assistant: s.context_assistant,
                context_user: s.context_user,
                context_system: s.context_system,
                context_warning: s.context_warning.clone(),
                loop_warning: s.loop_warning.clone(),
                instant_tok_s: s.instant_tok_s,
                last_prefill_tok_s: s.last_prefill_tok_s,
                model_vram_mib: s.model_vram_mib,
                model_ram_mib: s.model_ram_mib,
                model_gpu_name: s.model_gpu_name.clone(),
                dynamic_action: s.dynamic_action.clone(),
                subagent_parallel: s.subagent_parallel,
                secondary_candidates: s.secondary_candidates.iter().map(|c| SecondaryModelRec {
                    name: c.name.clone(),
                    target_gpu: c.target_gpu.clone(),
                    recommended_context: c.recommended_context,
                    max_safe_context: c.max_safe_context,
                    estimated_vram_mib: c.estimated_vram_mib,
                    fits_entirely_in_vram: c.fits_entirely_in_vram,
                    temperature: c.temperature,
                }).collect(),
                model_loaded: s.model_loaded,
                working_models: s.working_models.clone(),
                goals: s.goals.iter().map(|g| GoalRec { text: g.text.clone(), state: g.state.clone() }).collect(),
                labs_state: s.labs_state.as_ref().map(LabsRec::from),
                jobs: s
                    .jobs
                    .iter()
                    .map(|j| JobRec {
                        id: j.id.clone(),
                        label: j.label.clone(),
                        state: j.state.clone(),
                        code: j.code,
                        age: j.age.clone(),
                        command: j.command.clone(),
                        tail: j.tail.clone(),
                    })
                    .collect(),
                hold: s.hold.as_ref().map(|h| HoldRec { reason: h.reason.clone(), since_secs: h.since_secs, take_back: h.take_back, may_force: h.may_force }),
                replay: s.replay.as_ref().map(|r| ReplayRec {
                    hint: r.hint.clone(),
                    role: r.role.clone(),
                    model: r.model.clone(),
                    accepted: r.accepted,
                    picked: r.picked.clone(),
                    stage: r.stage.clone(),
                }),
            },
            busy: c.busy,
            approval: c.approval.as_ref().map(|a| ApprovalRec { id: a.id, tool: a.tool.clone(), summary: a.summary.clone() }),
            question: c.question.as_ref().map(|q| QuestionRec {
                id: q.id,
                question: q.question.clone(),
                options: q.options.iter().map(|o| OptionRec { label: o.label.clone(), description: o.description.clone(), preview: o.preview.clone() }).collect(),
            }),
            closed: c.closed,
            subagents: subagents.then(|| c.subagents.iter().map(SubagentRec::from).collect()),
        }
    }
}

/// What the user does in a session.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum InputRec {
    Prompt { text: String },
    Command { text: String },
    /// A setting changed from a screen (thinking, model, way of working): applied like the
    /// command, its report kept out of the conversation.
    Setting { text: String },
    Approve { id: u64, granted: bool },
    Answer { id: u64, choice: Option<u32>, text: Option<String> },
    Interrupt,
    Pause,
    Resume,
    Unqueue { index: u32 },
    Requeue { index: u32, text: String },
    /// An action on Po Labs (see `po_wire::Input::Labs`).
    Labs { action: String, id: Option<u32>, text: Option<String> },
    /// An action on a job running in the background: "stop".
    Job { action: String, id: String },
    /// The hand back during a pause a script put on the local engine.
    TakeBack,
}

impl From<InputRec> for po_wire::Input {
    fn from(i: InputRec) -> Self {
        match i {
            InputRec::Prompt { text } => po_wire::Input::Prompt { text },
            InputRec::Command { text } => po_wire::Input::Command { text, quiet: false },
            InputRec::Setting { text } => po_wire::Input::Command { text, quiet: true },
            InputRec::Approve { id, granted } => po_wire::Input::Approve { id, granted },
            InputRec::Answer { id, choice, text } => po_wire::Input::Answer { id, choice, text },
            InputRec::Interrupt => po_wire::Input::Interrupt,
            InputRec::Pause => po_wire::Input::Pause,
            InputRec::Resume => po_wire::Input::Resume,
            InputRec::Unqueue { index } => po_wire::Input::Unqueue { index },
            InputRec::Requeue { index, text } => po_wire::Input::Requeue { index, text },
            InputRec::Labs { action, id, text } => po_wire::Input::Labs { action, id, text },
            InputRec::Job { action, id } => po_wire::Input::Job { action, id },
            InputRec::TakeBack => po_wire::Input::TakeBack,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MenuItemRec {
    pub label: String,
    pub detail: String,
    /// run, show, fill.
    pub action: String,
    pub command: String,
    pub current: bool,
    /// The menu to open again once the command ran.
    pub then: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MenuRec {
    pub title: String,
    pub note: Option<String>,
    pub items: Vec<MenuItemRec>,
    /// The command line of the menu Back goes to.
    pub back: Option<String>,
    /// Asked again every second while open.
    pub live: bool,
    /// Something is under way.
    pub busy: bool,
}

impl From<po_wire::Menu> for MenuRec {
    fn from(m: po_wire::Menu) -> Self {
        Self {
            title: m.title,
            note: m.note,
            items: m
                .items
                .into_iter()
                .map(|i| MenuItemRec {
                    label: i.label,
                    detail: i.detail,
                    action: match i.action {
                        po_wire::MenuAction::Run => "run",
                        po_wire::MenuAction::Show => "show",
                        po_wire::MenuAction::Fill => "fill",
                    }
                    .into(),
                    command: i.command,
                    current: i.current,
                    then: i.then,
                })
                .collect(),
            back: m.back,
            live: m.live,
            busy: m.busy,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CommandRec {
    pub name: String,
    pub description: String,
}
