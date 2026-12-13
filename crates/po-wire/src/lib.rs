//! `po-wire` - what Po's remote control says, shared by the PC (each session, the service) and
//! the phone (`po-mobile`).
//!
//! Three things live here, and nothing that touches the network:
//!
//! - the **events** of a session, modelled on the agent's own (text arriving, a tool started,
//!   an approval asked…), plus what only the interface knew (the user's message, a command's
//!   report, the state of the status bar);
//! - the **conversation** those events build: the same data on both ends, so that the phone
//!   shows what the terminal shows without either side rendering for the other;
//! - the **journal**: events numbered in a ring, so that a phone coming back from a tunnel
//!   resumes from the last event it saw instead of downloading the whole session again.
//!
//! The format is JSON, one message per frame (a 4-byte length, then the text): readable when
//! something is off, and versioned by [`VERSION`].

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

pub mod msg;
pub use msg::*;

/// Version of the protocol. A peer speaking a newer one is told so instead of misread.
pub const VERSION: u32 = 1;

/// A tool's diff beyond this is cut: a phone has no use for a 2 MB rewrite, and a frame stays
/// small enough to go out at once.
pub const MAX_DIFF: usize = 64 * 1024;
/// A tool's output beyond this is cut: enough to read what it gave back on a phone.
pub const MAX_OUTPUT: usize = 16 * 1024;
/// What a running tool printed, kept from its end: a screen shows its last lines live.
pub const MAX_LIVE: usize = 8 * 1024;
/// A text beyond this is cut in a snapshot: a tool result pasted in full is not what a phone
/// shows anyway.
pub const MAX_TEXT: usize = 256 * 1024;
/// Items kept in a conversation: older ones fall off, like a terminal's scrollback.
pub const MAX_ITEMS: usize = 3000;

/// What a session lets be seen, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The conversation was replaced (a new session, a resumed one, a compaction): this is the
    /// whole of it.
    Reset { conversation: Box<Conversation> },
    /// A message of the user, whoever typed it (terminal or phone).
    User { text: String },
    TurnStarted,
    /// The model chosen for the coming call.
    Model { model: String },
    TextDelta { text: String },
    /// The full text of the answer the deltas were building.
    Text { text: String },
    /// Reasoning is arriving; only its size, unless the user asked to see it.
    ThinkingDelta { chars: usize },
    ThinkingText { text: String },
    Thinking { text: String },
    ToolStarted { name: String, summary: String },
    ToolFinished { name: String, summary: String, error: bool },
    ToolDiff { diff: String },
    /// What the tool that just finished gave back.
    ToolOutput { output: String },
    /// What the running tool printed since the last time: added to its output, whose end is kept.
    ToolLive { chunk: String },
    /// An image of the conversation (attached by the user, read by a tool), by its path on the
    /// PC: the phone asks for it with [`Request::Image`] to show it. `generated`: made by the
    /// Studio, which a touch opens on it.
    Image {
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        generated: bool,
    },
    ToolDenied { name: String, summary: String },
    /// The model asked a question and got this answer.
    Asked { question: String, answer: String },
    Delegated {
        agent: String,
        model: String,
        task: String,
        background: bool,
        /// The subagent's id (that of its card), so that a line leads to it and not to another of
        /// the same name. Empty from an older Po.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        card: String,
    },
    Notice { text: String },
    /// Something the user should hear of even away from the screen (the local engine paused by a
    /// script, a job started in the background): a note in the conversation, a notification on
    /// the phone.
    Heads {
        title: String,
        text: String,
        /// Also a note in the conversation; `false` when something else on screen already shows
        /// it (the pause's banner): a notification only.
        #[serde(default = "yes")]
        log: bool,
    },
    Error { text: String },
    /// A tool waits for the user's go-ahead; answerable from any end.
    Approval { id: u64, tool: String, summary: String },
    ApprovalDone { id: u64, granted: bool },
    Question { id: u64, question: String, options: Vec<QuestionOption> },
    QuestionDone { id: u64 },
    TurnEnded {
        interrupted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Duration, tokens, cost: the line the terminal writes under a turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// What the status bar shows changed.
    Status { status: Box<Status> },
    /// A `/…` command ran; what it said.
    CommandOutput { command: String, lines: Vec<OutLine> },
    /// What a subagent does (its text comes by whole lines).
    Subagent { update: Box<SubagentEvent> },
    /// The session ended.
    Closed,
    /// An event of a newer Po: passed over, instead of ending the feed.
    #[serde(other)]
    Unknown,
}

/// A subagent's step, as the phone follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum SubagentEvent {
    Started { id: String, agent: String, model: String, task: String, background: bool },
    Thinking { id: String, text: String },
    Text { id: String, text: String },
    /// What it says it is doing ("Progress: …"), for its card.
    Progress { id: String, text: String },
    Tool { id: String, name: String, summary: String },
    ToolDone { id: String, name: String, ok: bool },
    Paused { id: String },
    Finished { id: String, ok: bool },
}

impl SubagentEvent {
    pub fn id(&self) -> &str {
        match self {
            Self::Started { id, .. }
            | Self::Thinking { id, .. }
            | Self::Text { id, .. }
            | Self::Progress { id, .. }
            | Self::Tool { id, .. }
            | Self::ToolDone { id, .. }
            | Self::Paused { id }
            | Self::Finished { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentState {
    #[default]
    Running,
    Paused,
    Done,
    Failed,
}

/// A subagent of the session, and its own conversation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subagent {
    pub id: String,
    pub agent: String,
    pub model: String,
    pub task: String,
    pub background: bool,
    pub state: SubagentState,
    pub progress: Option<String>,
    pub items: Vec<Item>,
}

/// Subagents kept in a conversation, and rows kept of each.
pub const MAX_SUBAGENTS: usize = 24;
pub const MAX_SUBAGENT_ITEMS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// What the option shows when looked at closer (a result to compare, a code excerpt).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// A row of a command's report, with its shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutLine {
    Plain { text: String },
    Warn { text: String },
    Dim { text: String },
    Section { text: String },
    Item { name: String, detail: String },
    Field { key: String, value: String },
}

/// A model the session is waiting for: a server Po (or another Po) is loading.
///
/// Only what genuinely changes is carried - the model and the stage read from the server's log.
/// The elapsed time is not: a phone counts the seconds itself from `since_ms`, so a beat that
/// only ages the line does not add an event to the journal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Loading {
    pub model: String,
    /// What the loading is doing, already in the user's language ("loading the weights…").
    pub stage: String,
    /// When it started, epoch milliseconds.
    pub since_ms: u64,
    /// The model is being stopped, not loaded.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stopping: bool,
}

impl Loading {
    /// Seconds since it started, on the machine that reads it.
    pub fn elapsed(&self) -> u64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        now.saturating_sub(self.since_ms) / 1000
    }
}

/// A task that may be replayed by other models, as the phone shows it: a discreet chip while the
/// pack's model works, the choice of models once taken up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayInfo {
    /// The line to show.
    pub hint: String,
    pub role: String,
    /// The model doing it.
    pub model: String,
    pub accepted: bool,
    pub choices: Vec<String>,
    pub picked: Vec<String>,
    pub parallel: bool,
    /// `open` (the first run works, models being chosen), `running`, `comparing`.
    pub stage: String,
    /// At most this many models picked.
    pub max: u32,
}

/// What the status bar of a session says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub title: Option<String>,
    pub model: String,
    /// The model as people read it ("Qwen3.8 Flash Next"), or the user's own name for it.
    pub model_label: String,
    /// The model pinned with `/model`, if any.
    pub pinned: Option<String>,
    /// The model pack the session uses (`/model pack:<id>`), if any: its identifier.
    pub pack: Option<String>,
    /// A task the user may have replayed by other models (`/replay`), while it stands.
    pub replay: Option<ReplayInfo>,
    /// Models the session can use, for the phone's picker.
    pub models: Vec<String>,
    /// Their names as people read them, in the same order.
    pub model_labels: Vec<String>,
    /// What serves each of them (`strata`, `llama.cpp`, a cloud provider), in the same order.
    #[serde(default)]
    pub model_engines: Vec<String>,
    /// Plan, build, bypass.
    pub work_mode: String,
    /// Budget mode.
    pub budget: String,
    pub effort: Option<String>,
    pub busy: bool,
    pub context_used: u32,
    pub context_window: u32,
    pub cost: f64,
    /// Messages waiting for the end of the turn.
    pub queued: usize,
    /// Their text, oldest first.
    pub queue: Vec<String>,
    /// The turn is paused, waiting to go on.
    pub paused: bool,
    /// Po Labs is on in this session.
    pub labs: bool,
    /// What serves the model: `strata`, `llama.cpp`, a cloud provider.
    pub engine: String,
    /// Average speeds of the session's calls, tokens per second (0: not measured yet).
    pub generation_tok_s: f32,
    pub prefill_tok_s: f32,
    /// The project folder.
    pub workspace: String,
    /// A screen the session opened by itself and that waits for the user's choice (`/setup` at
    /// the first start): a phone opens it too, once.
    pub offer: Option<String>,
    /// A model is being loaded for this session: what the terminal's progress line says, sent
    /// to every end following the session. `None` when nothing is loading.
    pub loading: Option<Loading>,
    /// Which GPU / card the model runs on (e.g. "GPU 0 (RTX 3090)", "Strata", "CPU").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    /// Current git branch name, if in a git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Git lines added since last commit.
    #[serde(default)]
    pub git_added: usize,
    /// Git lines removed since last commit.
    #[serde(default)]
    pub git_removed: usize,
    /// Tokens used by tool calls and tool outputs.
    #[serde(default)]
    pub context_tools: u32,
    /// Tokens used by model reasoning.
    #[serde(default)]
    pub context_thinking: u32,
    /// Tokens used by assistant answers.
    #[serde(default)]
    pub context_assistant: u32,
    /// Tokens used by user messages and uploaded files.
    #[serde(default)]
    pub context_user: u32,
    /// Tokens used by system prompt, tool definitions and template overhead.
    #[serde(default)]
    pub context_system: u32,
    /// Context warning notice above input when context threshold is reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_warning: Option<String>,
    /// Turn bounds warning notice when round-trip limit is reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_warning: Option<String>,
    /// Instant writing speed in real-time (current/latest generation tok/s).
    #[serde(default)]
    pub instant_tok_s: f32,
    /// Last call's prefill speed (reading tok/s of the latest prompt).
    #[serde(default)]
    pub last_prefill_tok_s: f32,
    /// Exact VRAM consumed by the model process in MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_vram_mib: Option<u64>,
    /// Exact RAM consumed by the model process in MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ram_mib: Option<u64>,
    /// Exact GPU name on which the active model is placed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_gpu_name: Option<String>,
    /// Second model currently running on secondary GPU/RAM, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_model: Option<String>,
    /// Ephemeral dynamic action progress line (e.g. "Reading main.rs...").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_action: Option<String>,
    /// Maximum concurrent sessions allowed (1 = sequential, 2+ = parallel).
    #[serde(default = "default_parallel_limit")]
    pub subagent_parallel: u32,
    /// Model assigned to subagents (default "session" or specific model).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_model: Option<String>,
    /// Models other than the session's at work right now, by their names (a subagent's model of
    /// the pack, started beside the session's or in its place).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub working_models: Vec<String>,
    /// Recommended second models that fit without overload on available GPU/RAM.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary_candidates: Vec<SecondaryModelRec>,
    /// The session's local model is in memory on its server (`Some(false)`: the server is down
    /// or has unloaded it, it loads again at the next request); `None` for a cloud model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_loaded: Option<bool>,
    /// The goals of the task in progress, in order, each with where it stands. Empty when no
    /// goals were set. The phone and the terminal show them so the user sees, at a glance, what
    /// the turn is working toward and what is already proven.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<GoalRec>,
    /// Where Po Labs stands and what its notebook holds, for a phone to show what the terminal
    /// shows (`None`: Po Labs is off in this session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labs_state: Option<LabsState>,
    /// The jobs Po started in the background (they run detached, outlive the session): the
    /// running ones first, then those that ended lately.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<JobRec>,
    /// The local engine is stopped on purpose by a script (`po hold`) and the turn waits for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<HoldRec>,
}

/// A job running detached, as the terminal's list shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JobRec {
    pub id: String,
    pub label: String,
    /// "running", "done", "failed", "ended", "stopped".
    pub state: String,
    /// Its exit code when known.
    pub code: Option<i32>,
    /// How long it has run, or ran ("12 min").
    pub age: String,
    /// The start of its command.
    pub command: String,
    /// The last lines of its output.
    pub tail: String,
}

/// A pause a script put on the local engine, and where the hand back stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HoldRec {
    pub reason: String,
    /// Seconds since it began.
    pub since_secs: u64,
    /// The hand back was asked of the script.
    pub take_back: bool,
    /// The script did not answer in time: the hand back can be forced.
    pub may_force: bool,
}

/// Po Labs as the terminal shows it: what it does, what it proposes, its notebook.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsState {
    /// "idle", "working" (alongside the session), "front" (in front, working), "paused",
    /// "busy" (a long work: building, undoing, sharing), "elsewhere" (held by another session).
    pub state: String,
    /// What it works on, or the long work under way.
    pub task: Option<String>,
    /// Its last step ("reading src/lib.rs").
    pub activity: Option<String>,
    /// What Po proposes now, as the terminal's card: "requests", "adjust", "verdict", "draft",
    /// "share"; `None` when it proposes nothing.
    pub ask: Option<String>,
    /// The project of the session that holds it, when `state` is "elsewhere".
    pub elsewhere: Option<String>,
    /// The requests still to do (waiting or on hold), in the order the user wants them done.
    pub requests: Vec<LabsRequest>,
    /// The requests already worked on (on trial, to try later, kept, undone, withdrawn), newest
    /// first: each with the sessions that worked on it, to read again.
    pub history: Vec<LabsRequest>,
    /// The request Po Labs works on now, if any.
    pub current: Option<u32>,
    /// The Po Labs session working on it (a saved session's id), to follow it.
    pub session: Option<String>,
    /// The changes whose test the user put off, oldest first.
    pub parked: Vec<LabsParked>,
    /// The change on trial, if any.
    pub trial: Option<LabsTrial>,
    /// The contributions written and waiting for the user's review.
    pub review: Vec<LabsContribution>,
    /// Requests already done (kept), for the count.
    pub done: u32,
    /// Why its last run alongside failed, until it is launched again.
    pub failed: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsRequest {
    pub id: u32,
    pub summary: String,
    /// "bug", "improvement" or "idea".
    pub kind: String,
    /// It touches Po's core rather than extending it.
    pub core: bool,
    pub date: String,
    /// "pending", "held", "trial", "later", "done", "dropped" or "refused".
    pub status: String,
    /// The Po Labs sessions that worked on it, oldest first (saved sessions' ids).
    pub sessions: Vec<String>,
}

/// A change whose test the user put off: built, out of Po Labs' workspace for now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsParked {
    /// Its last commit: the name every action on it uses.
    pub head: String,
    pub ids: Vec<u32>,
    pub summary: String,
    pub date: String,
    /// How to try it, written by Po Labs.
    pub test_plan: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsTrial {
    pub ids: Vec<u32>,
    pub summary: String,
    /// Waiting for the user's verdict (keep, undo, adjust); otherwise remarks wait for Po Labs.
    pub awaiting_verdict: bool,
    /// What the user asked to adjust, not taken up yet.
    pub revisions: Vec<String>,
    /// How to try it, written by Po Labs.
    pub test_plan: String,
    /// Built apart, so it can wait to be tried ("later").
    pub can_wait: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabsContribution {
    pub id: u32,
    pub title: String,
    /// What it changes, in the user's language, without jargon.
    pub user_summary: String,
    pub category: String,
    pub core: bool,
}

fn default_parallel_limit() -> u32 {
    1
}

fn yes() -> bool {
    true
}

/// One task goal and its last known state, for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalRec {
    pub text: String,
    /// "pending" (not checked yet), "met" (last check passed) or "failed" (last check did not).
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecondaryModelRec {
    pub name: String,
    pub target_gpu: String,
    pub recommended_context: u32,
    pub max_safe_context: u32,
    pub estimated_vram_mib: u64,
    pub fits_entirely_in_vram: bool,
    pub temperature: f32,
}

/// How a tool call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolState {
    Running,
    Done,
    Error,
    Denied,
}

/// A row of the conversation, as both ends show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    User {
        text: String,
        /// Its turn failed (the model or the engine in error, no answer): why. The user may send
        /// it again; Po never does by itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failed: Option<String>,
    },
    Assistant { text: String, streaming: bool },
    Thinking { text: String, chars: usize, streaming: bool },
    Tool {
        name: String,
        summary: String,
        state: ToolState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
        /// What it gave back.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        output: String,
    },
    Asked { question: String, answer: String },
    Delegation {
        agent: String,
        model: String,
        task: String,
        background: bool,
        /// The subagent's id (that of its card in `Conversation::subagents`); empty when unknown.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        card: String,
    },
    Notice { text: String, warn: bool },
    Output { command: String, lines: Vec<OutLine> },
    Summary { text: String },
    /// An image (its path on the PC, from the session's folder when relative): the phone asks
    /// for it with [`crate::Request::Image`]. `generated`: made by the Studio (a generation's
    /// result), which a touch opens on it.
    Image {
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        generated: bool,
    },
}

impl Item {
    fn streaming(&self) -> bool {
        matches!(self, Item::Assistant { streaming: true, .. } | Item::Thinking { streaming: true, .. })
    }

    fn finish(&mut self) {
        match self {
            Item::Assistant { streaming, .. } | Item::Thinking { streaming, .. } => *streaming = false,
            Item::Tool { state, .. } if *state == ToolState::Running => *state = ToolState::Done,
            _ => {}
        }
    }
}

/// An approval waiting, as shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApproval {
    pub id: u64,
    pub tool: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingQuestion {
    pub id: u64,
    pub question: String,
    pub options: Vec<QuestionOption>,
}

/// The conversation of a session, built from its events. The same code runs on the PC (to give
/// a phone its snapshot) and on the phone (to show it): they cannot drift apart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub items: Vec<Item>,
    pub status: Status,
    pub busy: bool,
    pub approval: Option<PendingApproval>,
    pub question: Option<PendingQuestion>,
    pub closed: bool,
    pub subagents: Vec<Subagent>,
    /// The subagents changed since [`Conversation::take_subagents_changed`]. Not sent.
    #[serde(skip)]
    subagents_dirty: bool,
    /// First item changed since [`Conversation::take_changes`]: a phone redraws from there
    /// instead of the whole list. Not sent.
    #[serde(skip)]
    dirty_from: Option<usize>,
}

/// Cuts a text on a character boundary, saying it was cut.
pub fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Keeps the end of `text`, at most `max` bytes, from the start of a line when one is near.
pub fn keep_end(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if let Some(newline) = text[start..].find('\n').filter(|n| *n < 200) {
        start += newline + 1;
    }
    text.drain(..start);
}

impl Conversation {
    pub fn new(items: Vec<Item>) -> Self {
        let mut conversation = Self { items, ..Self::default() };
        conversation.trim();
        conversation.dirty_from = Some(0);
        conversation
    }

    fn mark(&mut self, index: usize) {
        self.dirty_from = Some(self.dirty_from.map_or(index, |d| d.min(index)));
    }

    fn push(&mut self, item: Item) {
        self.items.push(item);
        let last = self.items.len() - 1;
        self.mark(last);
        self.trim();
    }

    fn trim(&mut self) {
        if self.items.len() > MAX_ITEMS {
            let extra = self.items.len() - MAX_ITEMS;
            self.items.drain(..extra);
            // What a phone had is shifted: it redraws everything.
            self.dirty_from = Some(0);
        }
    }

    /// Where the current turn starts: the last user message (items before it are history).
    fn turn_start(&self) -> usize {
        self.items.iter().rposition(|i| matches!(i, Item::User { .. })).unwrap_or(0)
    }

    /// The last item of the turn matching `pred`.
    fn find_in_turn(&self, pred: impl Fn(&Item) -> bool) -> Option<usize> {
        let start = self.turn_start();
        (start..self.items.len()).rev().find(|&i| pred(&self.items[i]))
    }

    /// Items changed since the last call: from which index, and that end of the list. `None`
    /// when nothing changed.
    pub fn take_changes(&mut self) -> Option<usize> {
        self.dirty_from.take().map(|d| d.min(self.items.len()))
    }

    /// Did the subagents change since the last call?
    pub fn take_subagents_changed(&mut self) -> bool {
        std::mem::take(&mut self.subagents_dirty)
    }

    fn subagent(&mut self, update: &SubagentEvent) {
        use SubagentEvent as S;
        self.subagents_dirty = true;
        if let S::Started { id, agent, model, task, background } = update {
            // A paused subagent resumes in its own card, its conversation kept.
            if let Some(found) = self.subagents.iter_mut().find(|s| &s.id == id)
                && found.state == SubagentState::Paused
            {
                found.state = SubagentState::Running;
                return;
            }
            let brief = Item::Delegation { agent: agent.clone(), model: model.clone(), task: task.clone(), background: *background, card: id.clone() };
            // A subagent that stopped before its end and is taken up again goes on in its card,
            // its conversation kept, the new instruction after it: the same subagent, not a new one.
            if let Some(found) = self.subagents.iter_mut().find(|s| &s.id == id) {
                found.state = SubagentState::Running;
                found.progress = None;
                found.items.push(brief);
                if found.items.len() > MAX_SUBAGENT_ITEMS {
                    let extra = found.items.len() - MAX_SUBAGENT_ITEMS;
                    found.items.drain(1..=extra);
                }
                return;
            }
            self.subagents.push(Subagent {
                id: id.clone(),
                agent: agent.clone(),
                model: model.clone(),
                task: task.clone(),
                background: *background,
                state: SubagentState::Running,
                progress: None,
                items: vec![brief],
            });
            if self.subagents.len() > MAX_SUBAGENTS {
                // The oldest finished one goes first; else simply the oldest.
                let at = self.subagents.iter().position(|s| matches!(s.state, SubagentState::Done | SubagentState::Failed)).unwrap_or(0);
                self.subagents.remove(at);
            }
            return;
        }
        let Some(sub) = self.subagents.iter_mut().find(|s| s.id == update.id()) else { return };
        let last_streaming = |items: &[Item], thinking: bool| -> Option<usize> {
            let last = items.len().checked_sub(1)?;
            let hit = if thinking {
                matches!(items[last], Item::Thinking { streaming: true, .. })
            } else {
                matches!(items[last], Item::Assistant { streaming: true, .. })
            };
            hit.then_some(last)
        };
        fn end_streams(items: &mut [Item]) {
            for item in items.iter_mut().filter(|i| i.streaming()) {
                item.finish();
            }
        }
        match update {
            S::Thinking { text, .. } => match last_streaming(&sub.items, true) {
                Some(i) => {
                    if let Item::Thinking { text: t, chars, .. } = &mut sub.items[i] {
                        t.push_str(text);
                        *chars += text.len();
                    }
                }
                None => {
                    end_streams(&mut sub.items);
                    sub.items.push(Item::Thinking { text: text.clone(), chars: text.len(), streaming: true });
                }
            },
            S::Text { text, .. } => match last_streaming(&sub.items, false) {
                Some(i) => {
                    if let Item::Assistant { text: t, .. } = &mut sub.items[i] {
                        t.push_str(text);
                    }
                }
                None => {
                    end_streams(&mut sub.items);
                    sub.items.push(Item::Assistant { text: text.clone(), streaming: true });
                }
            },
            S::Progress { text, .. } => sub.progress = Some(text.clone()),
            S::Tool { name, summary, .. } => {
                end_streams(&mut sub.items);
                sub.items.push(Item::Tool { name: name.clone(), summary: summary.clone(), state: ToolState::Running, diff: None, output: String::new() });
            }
            S::ToolDone { name, ok, .. } => {
                if let Some(Item::Tool { state, .. }) =
                    sub.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { name: n, state: ToolState::Running, .. } if n == name))
                {
                    *state = if *ok { ToolState::Done } else { ToolState::Error };
                }
            }
            S::Paused { .. } => {
                end_streams(&mut sub.items);
                sub.state = SubagentState::Paused;
            }
            S::Finished { ok, .. } => {
                end_streams(&mut sub.items);
                for item in &mut sub.items {
                    if let Item::Tool { state, .. } = item
                        && *state == ToolState::Running
                    {
                        *state = if *ok { ToolState::Done } else { ToolState::Error };
                    }
                }
                sub.state = if *ok { SubagentState::Done } else { SubagentState::Failed };
            }
            S::Started { .. } => {}
        }
        if sub.items.len() > MAX_SUBAGENT_ITEMS {
            let extra = sub.items.len() - MAX_SUBAGENT_ITEMS;
            // The brief stays at the top.
            sub.items.drain(1..=extra);
        }
    }

    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::Reset { conversation } => {
                *self = (**conversation).clone();
                self.dirty_from = Some(0);
                self.subagents_dirty = true;
            }
            Event::User { text } => self.push(Item::User { text: text.clone(), failed: None }),
            Event::Image { path, generated } => self.push(Item::Image { path: path.clone(), generated: *generated }),
            Event::TurnStarted => self.busy = true,
            Event::Model { model } => self.status.model = model.clone(),
            Event::TextDelta { text } => match self.find_in_turn(|i| matches!(i, Item::Assistant { streaming: true, .. })) {
                Some(i) if i + 1 == self.items.len() => {
                    if let Item::Assistant { text: t, .. } = &mut self.items[i] {
                        t.push_str(text);
                    }
                    self.mark(i);
                }
                _ => self.push(Item::Assistant { text: text.clone(), streaming: true }),
            },
            Event::Text { text } => match self.find_in_turn(|i| matches!(i, Item::Assistant { streaming: true, .. })) {
                Some(i) => {
                    self.items[i] = Item::Assistant { text: text.clone(), streaming: false };
                    self.mark(i);
                }
                None if text.trim().is_empty() => {}
                None => self.push(Item::Assistant { text: text.clone(), streaming: false }),
            },
            Event::ThinkingDelta { chars } => match self.find_in_turn(|i| matches!(i, Item::Thinking { streaming: true, .. })) {
                Some(i) => {
                    if let Item::Thinking { chars: c, .. } = &mut self.items[i] {
                        *c += chars;
                    }
                    self.mark(i);
                }
                None => self.push(Item::Thinking { text: String::new(), chars: *chars, streaming: true }),
            },
            Event::ThinkingText { text } => match self.find_in_turn(|i| matches!(i, Item::Thinking { streaming: true, .. })) {
                Some(i) => {
                    if let Item::Thinking { text: t, .. } = &mut self.items[i] {
                        t.push_str(text);
                    }
                    self.mark(i);
                }
                None => self.push(Item::Thinking { text: text.clone(), chars: text.len(), streaming: true }),
            },
            Event::Thinking { text } => match self.find_in_turn(|i| matches!(i, Item::Thinking { streaming: true, .. })) {
                Some(i) => {
                    let chars = match &self.items[i] {
                        Item::Thinking { chars, .. } => (*chars).max(text.len()),
                        _ => text.len(),
                    };
                    self.items[i] = Item::Thinking { text: text.clone(), chars, streaming: false };
                    self.mark(i);
                }
                None if text.trim().is_empty() => {}
                None => self.push(Item::Thinking { text: text.clone(), chars: text.len(), streaming: false }),
            },
            Event::ToolStarted { name, summary } => {
                // A tool starts once the model is done writing this step.
                self.finish_streaming();
                self.push(Item::Tool { name: name.clone(), summary: summary.clone(), state: ToolState::Running, diff: None, output: String::new() });
            }
            Event::ToolFinished { name, summary, error } => {
                let state = if *error { ToolState::Error } else { ToolState::Done };
                match self.find_in_turn(|i| matches!(i, Item::Tool { name: n, state: ToolState::Running, .. } if n == name)) {
                    Some(i) => {
                        if let Item::Tool { summary: s, state: st, .. } = &mut self.items[i] {
                            if !summary.is_empty() {
                                *s = summary.clone();
                            }
                            *st = state;
                        }
                        self.mark(i);
                    }
                    None => self.push(Item::Tool { name: name.clone(), summary: summary.clone(), state, diff: None, output: String::new() }),
                }
            }
            Event::ToolLive { chunk } => {
                if let Some(i) = self.find_in_turn(|i| matches!(i, Item::Tool { state: ToolState::Running, .. })) {
                    if let Item::Tool { output: o, .. } = &mut self.items[i] {
                        o.push_str(chunk);
                        keep_end(o, MAX_LIVE);
                    }
                    self.mark(i);
                }
            }
            Event::ToolOutput { output } => {
                if let Some(i) = self.find_in_turn(|i| matches!(i, Item::Tool { state: ToolState::Done | ToolState::Error, .. })) {
                    if let Item::Tool { output: o, .. } = &mut self.items[i] {
                        *o = clip(output, MAX_OUTPUT);
                    }
                    self.mark(i);
                }
            }
            Event::ToolDiff { diff } => {
                if let Some(i) = self.find_in_turn(|i| matches!(i, Item::Tool { state: ToolState::Done | ToolState::Error, .. })) {
                    if let Item::Tool { diff: d, .. } = &mut self.items[i] {
                        *d = Some(clip(diff, MAX_DIFF));
                    }
                    self.mark(i);
                }
            }
            Event::ToolDenied { name, summary } => {
                match self.find_in_turn(|i| matches!(i, Item::Tool { name: n, state: ToolState::Running, .. } if n == name)) {
                    Some(i) => {
                        if let Item::Tool { state, .. } = &mut self.items[i] {
                            *state = ToolState::Denied;
                        }
                        self.mark(i);
                    }
                    None => self.push(Item::Tool { name: name.clone(), summary: summary.clone(), state: ToolState::Denied, diff: None, output: String::new() }),
                }
            }
            Event::Asked { question, answer } => self.push(Item::Asked { question: question.clone(), answer: answer.clone() }),
            Event::Delegated { agent, model, task, background, card } => self.push(Item::Delegation {
                agent: agent.clone(),
                model: model.clone(),
                task: task.clone(),
                background: *background,
                card: card.clone(),
            }),
            Event::Notice { text } => self.push(Item::Notice { text: text.clone(), warn: false }),
            Event::Heads { text, log: true, .. } => self.push(Item::Notice { text: text.clone(), warn: true }),
            Event::Heads { log: false, .. } => {}
            Event::Error { text } => self.push(Item::Notice { text: text.clone(), warn: true }),
            Event::Approval { id, tool, summary } => {
                self.approval = Some(PendingApproval { id: *id, tool: tool.clone(), summary: summary.clone() })
            }
            Event::ApprovalDone { id, .. } => {
                if self.approval.as_ref().is_some_and(|a| a.id == *id) {
                    self.approval = None;
                }
            }
            Event::Question { id, question, options } => {
                self.question = Some(PendingQuestion { id: *id, question: question.clone(), options: options.clone() })
            }
            Event::QuestionDone { id } => {
                if self.question.as_ref().is_some_and(|q| q.id == *id) {
                    self.question = None;
                }
            }
            Event::TurnEnded { error, summary, .. } => {
                self.busy = false;
                self.finish_streaming();
                let start = self.turn_start();
                for i in start..self.items.len() {
                    if matches!(self.items[i], Item::Tool { state: ToolState::Running, .. }) {
                        if error.is_some() {
                            if let Item::Tool { state, .. } = &mut self.items[i] {
                                *state = ToolState::Error;
                            }
                        } else {
                            self.items[i].finish();
                        }
                        self.mark(i);
                    }
                }
                self.approval = None;
                self.question = None;
                if let Some(error) = error {
                    // The message of the turn says it failed: the phone offers to send it again.
                    if let Some(Item::User { failed, .. }) = self.items.get_mut(start) {
                        *failed = Some(error.clone());
                        self.mark(start);
                    }
                    self.push(Item::Notice { text: error.clone(), warn: true });
                }
                if let Some(summary) = summary {
                    self.push(Item::Summary { text: summary.clone() });
                }
            }
            Event::Status { status } => self.status = (**status).clone(),
            Event::CommandOutput { command, lines } => self.push(Item::Output { command: command.clone(), lines: lines.clone() }),
            Event::Subagent { update } => self.subagent(update),
            Event::Unknown => {}
            Event::Closed => {
                self.closed = true;
                self.busy = false;
                self.approval = None;
                self.question = None;
            }
        }
    }

    fn finish_streaming(&mut self) {
        let start = self.turn_start();
        for i in start..self.items.len() {
            if self.items[i].streaming() {
                self.items[i].finish();
                self.mark(i);
            }
        }
    }

    /// The conversation as sent in a snapshot: long texts cut.
    pub fn for_snapshot(&self) -> Conversation {
        let mut out = self.clone();
        for item in &mut out.items {
            match item {
                Item::User { text, .. } | Item::Assistant { text, .. } | Item::Thinking { text, .. } => *text = clip(text, MAX_TEXT),
                Item::Tool { diff, output, .. } => {
                    if let Some(diff) = diff {
                        *diff = clip(diff, MAX_DIFF);
                    }
                    *output = clip(output, MAX_OUTPUT);
                }
                _ => {}
            }
        }
        for sub in &mut out.subagents {
            for item in &mut sub.items {
                if let Item::Assistant { text, .. } | Item::Thinking { text, .. } = item {
                    *text = clip(text, MAX_TEXT);
                }
            }
        }
        out.dirty_from = None;
        out
    }
}

/// Events numbered in a ring, with the conversation they built: what a session keeps for the
/// phones that follow it.
///
/// `epoch` names this run of the session: numbers restart with a new process, and a phone
/// holding number 812 of the previous run must not take number 812 of this one for the same.
#[derive(Debug, Clone)]
pub struct Journal {
    pub epoch: String,
    /// Number of the next event.
    next: u64,
    events: VecDeque<(u64, Event)>,
    capacity: usize,
    conversation: Conversation,
}

/// What a phone gets when it (re)subscribes.
#[derive(Debug, Clone, PartialEq)]
pub enum Catchup {
    /// The events it missed, in order (possibly none).
    Events(Vec<(u64, Event)>),
    /// Too far behind, or another run: the whole conversation, as of event `seq`.
    Snapshot { seq: u64, conversation: Box<Conversation> },
}

impl Journal {
    /// Default ring: a long turn of a fast model sends a few thousand fragments; a phone in a
    /// tunnel for a minute must still find its place.
    pub const CAPACITY: usize = 20_000;

    pub fn new(epoch: impl Into<String>, capacity: usize) -> Self {
        Self { epoch: epoch.into(), next: 1, events: VecDeque::new(), capacity: capacity.max(1), conversation: Conversation::default() }
    }

    /// Appends an event; its number.
    pub fn push(&mut self, event: Event) -> u64 {
        self.conversation.apply(&event);
        let seq = self.next;
        self.next += 1;
        // A reset makes everything before it useless to replay: dropping it keeps the ring for
        // what follows.
        if matches!(event, Event::Reset { .. }) {
            self.events.clear();
        }
        self.events.push_back((seq, event));
        while self.events.len() > self.capacity {
            self.events.pop_front();
        }
        seq
    }

    /// Number of the last event, 0 before any.
    pub fn last(&self) -> u64 {
        self.next - 1
    }

    pub fn conversation(&self) -> &Conversation {
        &self.conversation
    }

    /// What a phone that last saw event `seq` of run `epoch` needs.
    pub fn since(&self, epoch: Option<&str>, seq: u64) -> Catchup {
        let snapshot = || Catchup::Snapshot { seq: self.last(), conversation: Box::new(self.conversation.for_snapshot()) };
        if epoch != Some(self.epoch.as_str()) || seq > self.last() {
            return snapshot();
        }
        if seq == self.last() {
            return Catchup::Events(Vec::new());
        }
        match self.events.front() {
            // Everything after `seq` is still in the ring.
            Some((first, _)) if *first <= seq + 1 => {
                Catchup::Events(self.events.iter().filter(|(n, _)| *n > seq).cloned().collect())
            }
            _ => snapshot(),
        }
    }
}

/// A frame: 4 bytes of length (big-endian), then the JSON text.
pub fn encode<T: Serialize>(message: &T) -> Vec<u8> {
    let body = serde_json::to_vec(message).unwrap_or_default();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// Beyond this, a frame is refused: nothing legitimate comes close (a snapshot is bounded by
/// [`MAX_ITEMS`] and the clipping), and a hostile length must not make us allocate gigabytes.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    TooLarge(usize),
    Invalid(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::TooLarge(n) => write!(f, "frame of {n} bytes refused"),
            FrameError::Invalid(e) => write!(f, "invalid frame: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Reads frames out of bytes as they arrive, whatever the cuts.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole frame's body, if one is there.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.buffer.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([self.buffer[0], self.buffer[1], self.buffer[2], self.buffer[3]]) as usize;
        if len > MAX_FRAME {
            return Err(FrameError::TooLarge(len));
        }
        if self.buffer.len() < 4 + len {
            return Ok(None);
        }
        let body = self.buffer[4..4 + len].to_vec();
        self.buffer.drain(..4 + len);
        Ok(Some(body))
    }

    /// The next whole frame, read as `T`.
    pub fn next_message<T: for<'de> Deserialize<'de>>(&mut self) -> Result<Option<T>, FrameError> {
        match self.next_frame()? {
            Some(body) => serde_json::from_slice(&body).map(Some).map_err(|e| FrameError::Invalid(e.to_string())),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
